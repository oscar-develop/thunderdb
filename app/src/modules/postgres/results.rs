//! Result pieces shared by the query tabs and the data tabs: columns with their
//! type, cells, value viewer and the `EXPLAIN` plan as a tree.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{
    self, Align, Frame, Id, Layout, Margin, RichText, ScrollArea, Sense, Spinner, Ui, vec2,
};
use thunderdb_core::UiError;
use thunderdb_core::value::ValueDoc;
use thunderdb_postgres::explain::{Plan, PlanNode};
use thunderdb_postgres::export::{ColumnInfo, ValueKind};
use thunderdb_postgres::query::Cells;
use thunderdb_postgres::session::{Inspect, PgCmd};

use super::explorer::Link;
use crate::i18n::{self, number, tr};
use crate::theme::{self, palette};
use crate::widgets::table::{Cell, CellKind, Column, TableSource};
use crate::widgets::value_view::ValueViewer;

/// Result of a statement.
#[derive(Default)]
pub struct Output {
    /// First word of the statement: `SELECT`, `INSERT`…
    pub verb: String,
    /// The statement as it was sent, to export it.
    pub sql: String,
    pub columns: Vec<ColumnInfo>,
    pub rows: Vec<Cells>,
    /// Cut cells: the whole value is in a temporary file.
    pub big: HashMap<(usize, usize), PathBuf>,
    /// Rows returned or affected, at the end. `None` while there are rows left to read.
    pub count: Option<u64>,
    pub kept: usize,
    /// Rows left: "Keep loading".
    pub more: bool,
    pub elapsed: Option<Duration>,
    pub error: Option<UiError>,
    pub plan: Option<Arc<Plan>>,
}

impl Output {
    /// Value for a cell's viewer.
    pub fn inspect(&self, row: usize, column: usize) -> Option<Inspect> {
        let bytea = self
            .columns
            .get(column)
            .is_some_and(|c| c.kind == ValueKind::Bytea);
        if let Some(path) = self.big.get(&(row, column)) {
            return Some(Inspect::File {
                path: path.clone(),
                bytea,
            });
        }
        let text = self.rows.get(row)?.get(column)?.as_deref()?;
        Some(Inspect::Text {
            text: text.to_owned(),
            bytea,
        })
    }
}

/// Table columns with a width computed from the header and the first rows.
pub fn table_columns(columns: &[ColumnInfo], rows: &[Cells], ui: &Ui) -> Vec<Column> {
    let char_width = ui
        .fonts_mut(|f| f.glyph_width(&theme::body(), '0'))
        .max(6.0);
    columns
        .iter()
        .enumerate()
        .map(|(c, info)| {
            let sample = rows.iter().take(200).filter_map(|r| r.get(c)?.as_deref());
            let longest = sample
                .clone()
                .map(|v| v.chars().take(60).count())
                .max()
                .unwrap_or(4)
                .max(info.name.chars().count() + 2)
                .max(info.type_name.chars().count());
            // Without a type (it couldn't be prepared), it checks whether they look like numbers.
            let numeric = match info.kind {
                ValueKind::Number => true,
                ValueKind::Text if info.type_name.is_empty() => {
                    sample.clone().next().is_some()
                        && sample.clone().all(|v| v.parse::<f64>().is_ok())
                }
                _ => false,
            };
            Column {
                title: info.name.clone(),
                detail: info.type_name.clone(),
                width: (longest as f32 * char_width + 20.0).clamp(60.0, 420.0),
                align_right: numeric,
            }
        })
        .collect()
}

/// One line per cell: line breaks are shown as ¶.
pub fn one_line(text: &str) -> Cow<'_, str> {
    if text.contains(['\n', '\r']) {
        text.replace("\r\n", "¶").replace(['\n', '\r'], "¶").into()
    } else {
        Cow::Borrowed(text)
    }
}

pub fn value_cell<'a>(value: Option<&'a str>, kind: ValueKind) -> Cell<'a> {
    match value {
        Some(text) => Cell {
            text: one_line(text),
            kind: if kind == ValueKind::Number {
                CellKind::Number
            } else {
                CellKind::Text
            },
        },
        None => Cell {
            text: "NULL".into(),
            kind: CellKind::Null,
        },
    }
}

pub struct ResultRows<'a> {
    pub columns: &'a [ColumnInfo],
    pub rows: &'a [Cells],
}

impl TableSource for ResultRows<'_> {
    fn rows(&self) -> usize {
        self.rows.len()
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let value = self
            .rows
            .get(row)
            .and_then(|r| r.get(column))
            .and_then(|v| v.as_deref());
        let kind = self.columns.get(column).map(|c| c.kind).unwrap_or_default();
        value_cell(value, kind)
    }

    fn copy_text(&self, row: usize, column: usize) -> String {
        self.rows
            .get(row)
            .and_then(|r| r.get(column))
            .and_then(|v| v.as_deref())
            .unwrap_or_default()
            .to_owned()
    }
}

enum ViewerState {
    Loading,
    Ready(ValueViewer),
    Failed(UiError),
    /// The cell is NULL: there's nothing to format.
    Null,
}

/// Cell viewer, next to the table.
pub struct CellViewer {
    ticket: u64,
    title: String,
    detail: String,
    state: ViewerState,
}

impl CellViewer {
    /// Asks for the value to be prepared off the interface.
    pub fn open(
        link: &Link,
        ticket: u64,
        title: &str,
        detail: &str,
        value: Option<Inspect>,
    ) -> Self {
        let state = match value {
            Some(value) => {
                link.send(PgCmd::Inspect { ticket, value });
                ViewerState::Loading
            }
            None => ViewerState::Null,
        };
        Self {
            ticket,
            title: title.to_owned(),
            detail: detail.to_owned(),
            state,
        }
    }

    pub fn inspected(&mut self, ticket: u64, result: Result<Arc<ValueDoc>, UiError>) {
        if ticket != self.ticket {
            return;
        }
        self.state = match result {
            Ok(doc) => {
                let mut viewer = ValueViewer::default();
                viewer.set(doc);
                ViewerState::Ready(viewer)
            }
            Err(e) => ViewerState::Failed(e),
        };
    }

    /// `true` if it closes.
    pub fn show(&mut self, ui: &mut Ui, id: Id) -> bool {
        let p = palette(ui);
        let mut close = false;
        Frame::new()
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&self.title).font(crate::theme::semibold(13.5)));
                    ui.weak(&self.detail);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close = ui.button(tr(i18n::CLOSE)).clicked();
                    });
                });
            });
        match &mut self.state {
            ViewerState::Loading => {
                ui.centered_and_justified(|ui| ui.add(Spinner::new()));
            }
            ViewerState::Ready(viewer) => viewer.show(ui, id),
            ViewerState::Failed(e) => {
                ui.colored_label(p.error, tr(e.title));
                ui.label(&e.detail);
            }
            ViewerState::Null => {
                ui.centered_and_justified(|ui| ui.weak("NULL"));
            }
        }
        close
    }
}

/// `EXPLAIN` plan as a tree, with each node's own time in a bar.
pub fn plan_ui(ui: &mut Ui, id: Id, plan: &Plan) {
    let p = palette(ui);
    Frame::new()
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(ms) = plan.planning_ms {
                    ui.weak(format!("{}: {}", tr(i18n::PLANNING), ms_label(ms)));
                }
                if let Some(ms) = plan.execution_ms {
                    ui.label(
                        RichText::new(format!("{}: {}", tr(i18n::EXECUTION), ms_label(ms)))
                            .color(p.accent_ink),
                    );
                }
            });
        });
    ScrollArea::both()
        .id_salt(id.with("scroll"))
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.add_space(4.0);
            plan_node(ui, id.with(0usize), &plan.root, plan.slowest_self_ms);
        });
}

fn plan_node(ui: &mut Ui, id: Id, node: &PlanNode, slowest: f64) {
    let p = palette(ui);
    let state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true);
    let header = state.show_header(ui, |ui| {
        ui.label(
            RichText::new(&node.title)
                .font(crate::theme::semibold(13.5))
                .font(theme::mono()),
        );
        ui.add_space(8.0);
        let mut facts = vec![format!(
            "{} {}",
            tr(i18n::COST),
            format_number(node.total_cost)
        )];
        facts.push(format!(
            "{} {}",
            tr(i18n::ESTIMATED),
            number(node.plan_rows as usize)
        ));
        ui.weak(facts.join(" · "));
        if let Some(actual) = node.actual_rows {
            let bad = node.misestimate().is_some_and(|m| m >= 10.0);
            let mut text = format!("{} {}", tr(i18n::ACTUAL), number(actual as usize));
            if node.loops > 1.0 {
                text.push_str(&format!(" × {}", number(node.loops as usize)));
            }
            ui.label(RichText::new(text).color(if bad { p.error } else { p.ink }));
        }
        if let Some(own) = node.self_ms {
            let (rect, _) = ui.allocate_exact_size(vec2(70.0, 8.0), Sense::hover());
            ui.painter().rect_filled(rect, 2.0, p.raised);
            let share = if slowest > 0.0 { own / slowest } else { 0.0 };
            let mut bar = rect;
            bar.set_width(rect.width() * share.clamp(0.0, 1.0) as f32);
            ui.painter().rect_filled(bar, 2.0, p.accent);
            ui.weak(ms_label(own));
        }
    });
    header.body(|ui| {
        for (key, value) in &node.details {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("{key}:"))
                        .color(p.muted)
                        .font(theme::small()),
                );
                ui.label(RichText::new(value).font(theme::small()));
            });
        }
        for (i, child) in node.children.iter().enumerate() {
            plan_node(ui, id.with(i), child, slowest);
        }
    });
}

fn format_number(value: f64) -> String {
    if value >= 100.0 {
        number(value.round() as usize)
    } else {
        crate::i18n::decimal(format!("{value:.2}"))
    }
}

pub fn ms_label(ms: f64) -> String {
    if ms < 1000.0 {
        crate::i18n::decimal(format!("{ms:.2} ms"))
    } else {
        crate::i18n::decimal(format!("{:.2} s", ms / 1000.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(one_line("a\r\nb\nc"), "a¶b¶c");
        assert_eq!(ms_label(1.5), "1,50 ms");
        assert_eq!(ms_label(2500.0), "2,50 s");
        assert_eq!(format_number(12345.6), "12.346");
        assert_eq!(format_number(0.5), "0,50");
    }
}
