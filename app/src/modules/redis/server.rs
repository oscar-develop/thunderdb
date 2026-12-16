//! Server status: the important things in big and everything else in a table that can be filtered.

use std::time::{Duration, Instant};

use eframe::egui::{
    Button, Frame, Id, Margin, Panel, ProgressBar, RichText, ScrollArea, Sense, TextEdit, Ui,
};
use thunderdb_core::{Text, UiError};
use thunderdb_redis::info::Report;
use thunderdb_redis::memory::{Group, MemoryReport, SlowEntry};
use thunderdb_redis::session::RedisCmd;

use super::keys::{Link, remaining};
use crate::i18n::{self, number, tr};
use crate::theme::palette;
use crate::widgets::table::{Cell, CellKind, Column, TableSource, TableState};
use crate::widgets::value_view::size_label;

const REFRESH: Duration = Duration::from_secs(2);

/// What the tab shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pane {
    Status,
    Memory,
    Slow,
}

pub struct ServerView {
    pane: Pane,
    memory: Option<MemoryReport>,
    analyzing: bool,
    memory_error: Option<UiError>,
    slow: Option<Vec<SlowEntry>>,
    slow_error: Option<UiError>,
    slow_table: TableState,
    slow_columns: Vec<Column>,
    zone: jiff::tz::TimeZone,
    report: Report,
    error: Option<UiError>,
    asked: Option<Instant>,
    waiting: bool,
    live: bool,
    filter: String,
    table: TableState,
    columns: Vec<Column>,
}

impl Default for ServerView {
    fn default() -> Self {
        let column = |width| Column {
            title: String::new(),
            detail: String::new(),
            width,
            align_right: false,
        };
        Self {
            pane: Pane::Status,
            memory: None,
            analyzing: false,
            memory_error: None,
            slow: None,
            slow_error: None,
            slow_table: TableState::default(),
            slow_columns: vec![
                column(70.0),
                column(170.0),
                column(100.0),
                column(520.0),
                column(220.0),
            ],
            zone: jiff::tz::TimeZone::system(),
            report: Report::default(),
            error: None,
            asked: None,
            waiting: false,
            live: true,
            filter: String::new(),
            table: TableState::default(),
            columns: vec![column(130.0), column(300.0), column(480.0)],
        }
    }
}

impl ServerView {
    pub fn arrived(&mut self, result: Result<Report, UiError>) {
        self.waiting = false;
        match result {
            Ok(report) => {
                self.report = report;
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }

    pub fn memory_arrived(&mut self, result: Result<MemoryReport, UiError>) {
        match result {
            Ok(report) => {
                self.analyzing = !report.done;
                self.memory = Some(report);
                self.memory_error = None;
            }
            Err(e) => {
                self.analyzing = false;
                self.memory_error = Some(e);
            }
        }
    }

    pub fn slowlog_arrived(&mut self, result: Result<Vec<SlowEntry>, UiError>) {
        match result {
            Ok(entries) => {
                self.slow = Some(entries);
                self.slow_error = None;
            }
            Err(e) => self.slow_error = Some(e),
        }
    }

    /// Forgets what was known: there is a new connection.
    pub fn reset(&mut self) {
        self.asked = None;
        self.waiting = false;
        self.analyzing = false;
    }

    /// Draws the tab. Returns the key to open in the explorer.
    pub fn ui(&mut self, ui: &mut Ui, link: &Link, read_only: bool) -> Option<Vec<u8>> {
        Panel::top("redis-server-panes")
            .frame(Frame::new().inner_margin(Margin {
                left: 10,
                right: 10,
                top: 6,
                bottom: 0,
            }))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (pane, title) in [
                        (Pane::Status, i18n::RD_STATUS),
                        (Pane::Memory, i18n::RD_BIG_KEYS),
                        (Pane::Slow, i18n::RD_SLOWLOG),
                    ] {
                        if ui.selectable_label(self.pane == pane, tr(title)).clicked() {
                            self.pane = pane;
                            if pane == Pane::Slow && self.slow.is_none() {
                                link.send(RedisCmd::SlowLog { reset: false });
                            }
                        }
                    }
                });
            });
        match self.pane {
            Pane::Status => {
                self.status(ui, link);
                None
            }
            Pane::Memory => self.memory_ui(ui, link),
            Pane::Slow => {
                self.slow_ui(ui, link, read_only);
                None
            }
        }
    }

    fn memory_ui(&mut self, ui: &mut Ui, link: &Link) -> Option<Vec<u8>> {
        let p = palette(ui);
        let mut open = None;
        Panel::top("redis-memory-bar")
            .frame(Frame::new().inner_margin(Margin::symmetric(10, 6)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if self.analyzing {
                        if ui.button(tr(i18n::STOP)).clicked() {
                            link.send(RedisCmd::StopAnalyze);
                            self.analyzing = false;
                        }
                    } else if ui
                        .button(tr(i18n::RD_ANALYZE))
                        .on_hover_text(tr(i18n::RD_ANALYZE_HELP))
                        .clicked()
                    {
                        link.send(RedisCmd::Analyze);
                        self.analyzing = true;
                        self.memory_error = None;
                    }
                    if let Some(r) = &self.memory {
                        ui.label(format!(
                            "{} / {} · {}",
                            number(r.scanned as usize),
                            i18n::count(r.total as usize, i18n::KEY, i18n::KEYS),
                            size_label(r.bytes as usize)
                        ));
                        if !r.done && r.total > 0 {
                            let done = r.scanned as f32 / r.total as f32;
                            ui.add(ProgressBar::new(done.min(1.0)).desired_width(160.0));
                        }
                    }
                });
                if let Some(e) = &self.memory_error {
                    ui.colored_label(p.error, format!("{}: {}", tr(e.title), e.detail));
                }
            });
        let Some(report) = &self.memory else {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.weak(tr(i18n::RD_ANALYZE_HELP));
            });
            return None;
        };
        let groups_width = 300.0;
        Panel::right("redis-memory-groups")
            .resizable(false)
            .exact_size(groups_width)
            .frame(Frame::new().inner_margin(Margin::symmetric(10, 4)))
            .show(ui, |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    groups(ui, tr(i18n::RD_BY_TYPE), &report.by_type, report.bytes);
                    ui.add_space(10.0);
                    groups(ui, tr(i18n::RD_BY_PREFIX), &report.by_prefix, report.bytes);
                });
            });
        Frame::new()
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.label(RichText::new(tr(i18n::RD_BIGGEST)).strong());
                ScrollArea::vertical().show(ui, |ui| {
                    for big in &report.top {
                        let name = String::from_utf8_lossy(&big.key);
                        let row = ui
                            .horizontal(|ui| {
                                ui.add_sized(
                                    [80.0, 18.0],
                                    eframe::egui::Label::new(
                                        RichText::new(size_label(big.bytes as usize))
                                            .color(p.number)
                                            .monospace(),
                                    )
                                    .selectable(false),
                                );
                                ui.add_sized(
                                    [60.0, 18.0],
                                    eframe::egui::Label::new(
                                        RichText::new(&big.kind).small().color(p.muted),
                                    )
                                    .selectable(false),
                                );
                                // No text selection: the click is for opening the key.
                                ui.add(
                                    eframe::egui::Label::new(
                                        RichText::new(name.as_ref()).monospace(),
                                    )
                                    .selectable(false)
                                    .truncate(),
                                );
                            })
                            .response
                            .interact(Sense::click())
                            .on_hover_text(tr(i18n::RD_OPEN_KEY));
                        if row.hovered() {
                            ui.painter().rect_stroke(
                                row.rect.expand(1.0),
                                4.0,
                                (1.0, p.selection),
                                eframe::egui::StrokeKind::Outside,
                            );
                        }
                        if row.double_clicked() || row.clicked() {
                            open = Some(big.key.clone());
                        }
                    }
                });
            });
        open
    }

    fn slow_ui(&mut self, ui: &mut Ui, link: &Link, read_only: bool) {
        Panel::top("redis-slow-bar")
            .frame(Frame::new().inner_margin(Margin::symmetric(10, 6)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.button(tr(i18n::RELOAD)).clicked() {
                        link.send(RedisCmd::SlowLog { reset: false });
                    }
                    if ui
                        .add_enabled(!read_only, Button::new(tr(i18n::RD_SLOWLOG_RESET)))
                        .on_hover_text(tr(i18n::RD_SLOWLOG_RESET_HELP))
                        .clicked()
                    {
                        link.send(RedisCmd::SlowLog { reset: true });
                    }
                    ui.weak(tr(i18n::RD_SLOWLOG_HELP));
                });
                if let Some(e) = &self.slow_error {
                    ui.colored_label(palette(ui).error, format!("{}: {}", tr(e.title), e.detail));
                }
            });
        for (column, title) in self.slow_columns.iter_mut().zip([
            "ID".into(),
            tr(i18n::RD_WHEN).to_owned(),
            tr(i18n::RD_DURATION).to_owned(),
            tr(i18n::RD_COMMAND).to_owned(),
            tr(i18n::RD_CLIENT).to_owned(),
        ]) {
            column.title = title;
        }
        let entries = self.slow.as_deref().unwrap_or_default();
        let rows: Vec<[String; 5]> = entries
            .iter()
            .map(|e| {
                let when = jiff::Timestamp::from_second(e.time)
                    .map(|t| {
                        t.to_zoned_datetime(self.zone.clone())
                            .strftime("%Y-%m-%d %H:%M:%S")
                            .to_string()
                    })
                    .unwrap_or_default();
                let duration = crate::i18n::decimal(format!("{:.2} ms", e.micros as f64 / 1000.0));
                [
                    e.id.to_string(),
                    when,
                    duration,
                    e.command.clone(),
                    e.client.clone(),
                ]
            })
            .collect();
        let id = Id::unique(("redis-slowlog", ui.scope_id()));
        self.slow_table
            .show(ui, id, &mut self.slow_columns, None, &Slow(rows));
    }

    fn status(&mut self, ui: &mut Ui, link: &Link) {
        let mut due = self.asked.is_none();
        if self.live && !self.waiting {
            let since = self.asked.map_or(REFRESH, |a| a.elapsed());
            due |= since >= REFRESH;
            ui.ctx()
                .request_repaint_after(REFRESH.saturating_sub(since));
        }
        Panel::top("redis-server")
            .frame(Frame::new().inner_margin(Margin::symmetric(10, 6)))
            .show(ui, |ui| {
                self.cards(ui);
                self.keyspaces(ui);
                ui.horizontal(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.filter)
                            .hint_text(tr(i18n::FILTER))
                            .desired_width(230.0),
                    );
                    ui.checkbox(&mut self.live, tr(i18n::LIVE));
                    if !self.live && ui.button(tr(i18n::RELOAD)).clicked() {
                        due = true;
                    }
                });
                if let Some(e) = &self.error {
                    let text = format!("{}: {}", tr(e.title), e.detail);
                    ui.colored_label(palette(ui).error, text);
                }
            });
        if due && !self.waiting {
            self.asked = Some(Instant::now());
            self.waiting = true;
            link.send(RedisCmd::Info);
        }
        for (column, title) in
            self.columns
                .iter_mut()
                .zip([i18n::SECTION, i18n::FIELD, i18n::VALUE])
        {
            column.title = tr(title).to_owned();
        }
        let wanted = self.filter.trim().to_lowercase();
        let sections = self.report.sections.iter();
        let rows = sections
            .flat_map(|s| s.fields.iter().map(|(n, v)| [s.name.as_str(), n, v]))
            .filter(|row| row.iter().any(|t| t.to_lowercase().contains(&wanted)))
            .collect();
        let id = Id::unique(("redis-info", ui.scope_id()));
        self.table
            .show(ui, id, &mut self.columns, None, &Fields(rows));
    }

    fn cards(&self, ui: &mut Ui) {
        let r = &self.report;
        let text = |name: &str| r.get(name).unwrap_or("—").to_owned();
        let count = |name: &str| {
            r.number(name)
                .map_or_else(|| "—".to_owned(), |n| number(n as usize))
        };
        let bytes = |name: &str| r.number(name).map(|n| size_label(n as usize));
        let uptime = r.number("uptime_in_seconds").map_or("—".into(), remaining);
        let mut memory_detail = format!(
            "{} {}",
            tr(i18n::PEAK),
            bytes("used_memory_peak").unwrap_or("—".into())
        );
        if let Some(limit) = r.number("maxmemory").filter(|m| *m > 0) {
            let limit = size_label(limit as usize);
            memory_detail = format!("{memory_detail} · {} {limit}", tr(i18n::MAXIMUM));
        }
        let hits = r
            .hit_rate()
            .map_or("—".into(), |h| crate::i18n::decimal(format!("{h:.1} %")));
        ui.horizontal_wrapped(|ui| {
            card(ui, i18n::UPTIME, &uptime, &text("redis_mode"));
            card(
                ui,
                i18n::MEMORY,
                &bytes("used_memory").unwrap_or("—".into()),
                &memory_detail,
            );
            let blocked = format!("{} {}", count("blocked_clients"), tr(i18n::BLOCKED));
            card(ui, i18n::CLIENTS, &count("connected_clients"), &blocked);
            let total = format!(
                "{} {}",
                count("total_commands_processed"),
                tr(i18n::IN_TOTAL)
            );
            let speed = count("instantaneous_ops_per_sec");
            card(ui, i18n::OPS_PER_SECOND, &speed, &total);
            let evicted = format!("{} {}", count("evicted_keys"), tr(i18n::EVICTED));
            card(ui, i18n::HIT_RATE, &hits, &evicted);
        });
    }

    fn keyspaces(&self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            for space in self.report.keyspaces() {
                ui.label(RichText::new(space.database).strong());
                ui.weak(format!(
                    "{}, {} {}",
                    i18n::count(space.keys as usize, i18n::KEY, i18n::KEYS),
                    number(space.expires as usize),
                    tr(i18n::WITH_EXPIRY)
                ));
                ui.add_space(10.0);
            }
        });
    }
}

/// List of groups with a bar of what each one takes up of the total.
fn groups(ui: &mut Ui, title: &str, groups: &[Group], total: u64) {
    let p = palette(ui);
    ui.label(RichText::new(title).strong());
    ui.spacing_mut().item_spacing.y = 2.0;
    for group in groups {
        ui.add_space(4.0);
        ui.add(eframe::egui::Label::new(RichText::new(&group.name).monospace()).truncate());
        ui.horizontal(|ui| {
            let share = if total > 0 {
                group.bytes as f32 / total as f32
            } else {
                0.0
            };
            let (rect, _) = ui.allocate_exact_size(eframe::egui::vec2(110.0, 6.0), Sense::hover());
            ui.painter().rect_filled(rect, 3.0, p.raised);
            let mut filled = rect;
            filled.set_width(rect.width() * share.clamp(0.0, 1.0));
            ui.painter().rect_filled(filled, 3.0, p.accent);
            ui.label(
                RichText::new(format!(
                    "{} · {}",
                    size_label(group.bytes as usize),
                    number(group.keys as usize)
                ))
                .small()
                .color(p.muted),
            );
        });
    }
}

fn card(ui: &mut Ui, title: Text, value: &str, detail: &str) {
    let p = palette(ui);
    Frame::new()
        .fill(p.raised)
        .corner_radius(8.0)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_min_width(130.0);
                ui.label(RichText::new(tr(title)).small().color(p.muted));
                ui.label(RichText::new(value).size(18.0).strong());
                ui.label(RichText::new(detail).small().color(p.muted));
            });
        });
}

struct Slow(Vec<[String; 5]>);

impl TableSource for Slow {
    fn rows(&self) -> usize {
        self.0.len()
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        Cell {
            text: self.0[row][column].as_str().into(),
            kind: if column == 2 {
                CellKind::Number
            } else {
                CellKind::Text
            },
        }
    }
}

struct Fields<'a>(Vec<[&'a str; 3]>);

impl TableSource for Fields<'_> {
    fn rows(&self) -> usize {
        self.0.len()
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        Cell {
            text: self.0[row][column].into(),
            kind: if column == 0 {
                CellKind::Null
            } else {
                CellKind::Text
            },
        }
    }
}
