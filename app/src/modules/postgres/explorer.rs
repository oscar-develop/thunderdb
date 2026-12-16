//! Schema explorer: lazy tree loaded as each node is expanded.

use std::borrow::Cow;

use eframe::egui::{Color32, Frame, Id, Margin, Panel, RichText, Spinner, Ui};
use thunderdb_core::link::UiLink;
use thunderdb_core::{Text, UiError};
use thunderdb_postgres::catalog::{GroupKind, Loaded, NodeRef, ObjectKind};
use thunderdb_postgres::ddl::DdlRef;
use thunderdb_postgres::session::{PgCmd, PgEvt};
use thunderdb_postgres::tree::{LoadState, Request, SchemaTree, Ticket};

use crate::i18n::{self, number, tr};
use crate::theme::{Palette, palette};
use crate::widgets::list::ListState;
use crate::widgets::tree_view::{TreeEvent, TreeRow, TreeSource, tree_view};
use crate::widgets::value_view::size_label;

pub type Link = UiLink<PgCmd, PgEvt>;

pub struct Explorer {
    tree: SchemaTree,
    list: ListState,
    home: String,
    /// The profile's database expands by itself the first time.
    opened_home: bool,
    error: Option<UiError>,
}

/// What the explorer asks of the rest of the view.
pub enum ExplorerAction {
    /// Write a name in the editor (double click on an object that isn't a table).
    Insert(String),
    /// View the data of a table or view (double click).
    Data {
        database: String,
        oid: u32,
        title: String,
    },
    /// View an object's DDL in a new tab.
    Ddl(DdlRef),
}

/// Tables and views: the things that have rows to see.
fn has_rows(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Table
            | ObjectKind::PartitionedTable
            | ObjectKind::ForeignTable
            | ObjectKind::View
            | ObjectKind::MaterializedView
    )
}

fn data_action(item: &thunderdb_postgres::catalog::Item) -> Option<ExplorerAction> {
    match (&item.node, has_rows(item.kind)) {
        (Some(NodeRef::Relation { database, oid, .. }), true) => Some(ExplorerAction::Data {
            database: database.clone(),
            oid: *oid,
            title: item.qualified.clone(),
        }),
        _ => None,
    }
}

impl Explorer {
    pub fn new(home: String) -> Self {
        Self {
            tree: SchemaTree::default(),
            list: ListState::default(),
            home,
            opened_home: false,
            error: None,
        }
    }

    /// Starts again, for example when reconnecting.
    pub fn reset(&mut self, link: &Link) {
        self.list = ListState::default();
        self.error = None;
        self.opened_home = false;
        let request = self.tree.reset();
        send(link, request);
    }

    pub fn loaded(&mut self, link: &Link, ticket: u64, result: Result<Loaded, UiError>) {
        if let Err(e) = &result {
            self.error = Some(e.clone());
        }
        self.tree.loaded(Ticket::from_raw(ticket), result);
        if !self.opened_home
            && self.tree.root == LoadState::Loaded
            && let Some(row) = self.tree.find(None, &self.home)
        {
            self.opened_home = true;
            if let Some(request) = self.tree.toggle(row) {
                send(link, request);
            }
        }
    }

    /// Databases that can be chosen, in the server's order.
    /// Shows an error at the bottom of the explorer.
    pub fn set_error(&mut self, error: UiError) {
        self.error = Some(error);
    }

    pub fn databases(&self) -> Vec<String> {
        (0..self.tree.len())
            .filter_map(|i| self.tree.row(i))
            .filter(|r| r.depth == 0 && r.item.kind == ObjectKind::Database)
            .map(|r| r.item.name.clone())
            .collect()
    }

    pub fn ui(&mut self, ui: &mut Ui, link: &Link) -> Option<ExplorerAction> {
        let margin = Margin::symmetric(10, 6);
        let mut action = None;
        Panel::top("pg-explorer-bar")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| {
                // If it doesn't all fit on one line, the buttons move to the next one.
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tr(i18n::EXPLORER)).strong());
                    if self.tree.is_loading() {
                        ui.add(Spinner::new().size(12.0));
                    }
                    {
                        let refresh = ui
                            .small_button(tr(i18n::REFRESH))
                            .on_hover_text(tr(i18n::REFRESH_HELP));
                        if refresh.clicked() {
                            let request = self.tree.refresh(self.list.selected);
                            if self.list.selected.is_none() {
                                self.opened_home = false;
                            }
                            send(link, request);
                        }
                        let selected = self
                            .list
                            .selected
                            .and_then(|row| self.tree.row(row))
                            .map(|r| r.item);
                        let data = selected.and_then(data_action);
                        if ui
                            .add_enabled(
                                data.is_some(),
                                eframe::egui::Button::new(tr(i18n::VIEW_DATA)).small(),
                            )
                            .on_hover_text(tr(i18n::VIEW_DATA_HELP))
                            .clicked()
                        {
                            action = data;
                        }
                        let ddl = selected.and_then(|i| i.ddl.clone());
                        if ui
                            .add_enabled(ddl.is_some(), eframe::egui::Button::new("DDL").small())
                            .on_hover_text(tr(i18n::PG_DDL_HELP))
                            .clicked()
                            && let Some(ddl) = ddl
                        {
                            action = Some(ExplorerAction::Ddl(ddl));
                        }
                        let insert = selected.filter(|i| i.kind != ObjectKind::Group);
                        if ui
                            .add_enabled(
                                insert.is_some(),
                                eframe::egui::Button::new(tr(i18n::INSERT_NAME)).small(),
                            )
                            .on_hover_text(tr(i18n::INSERT_NAME_HELP))
                            .clicked()
                            && let Some(item) = insert
                        {
                            action = Some(ExplorerAction::Insert(item.qualified.clone()));
                        }
                    }
                });
            });
        if let Some(error) = &self.error {
            let p = palette(ui);
            let close = Panel::bottom("pg-explorer-error")
                .frame(Frame::new().inner_margin(margin))
                .show(ui, |ui| {
                    ui.colored_label(p.error, tr(error.title));
                    ui.label(RichText::new(&error.detail).small());
                    ui.small_button(tr(i18n::CLOSE)).clicked()
                })
                .inner;
            if close {
                self.error = None;
            }
        }
        match &self.tree.root {
            LoadState::Loading if self.tree.is_empty() => {
                ui.vertical_centered(|ui| {
                    ui.add_space(20.0);
                    ui.add(Spinner::new());
                });
                return None;
            }
            LoadState::Failed(e) => {
                let e = e.clone();
                ui.vertical_centered(|ui| {
                    ui.add_space(20.0);
                    ui.label(tr(e.title));
                    ui.weak(&e.detail);
                    if ui.button(tr(i18n::RETRY)).clicked() {
                        self.reset(link);
                    }
                });
                return None;
            }
            _ => {}
        }
        let id = Id::unique(("pg-tree", ui.scope_id()));
        let source = Rows {
            tree: &self.tree,
            p: palette(ui),
        };
        let out = tree_view(ui, id, &mut self.list, &source);
        if action.is_some() {
            return action;
        }
        match out.event? {
            TreeEvent::Toggle(row) => {
                if let Some(request) = self.tree.toggle(row) {
                    send(link, request);
                }
                None
            }
            TreeEvent::Open(row) => {
                let item = self.tree.row(row)?.item;
                data_action(item).or_else(|| {
                    (item.kind != ObjectKind::Group)
                        .then(|| ExplorerAction::Insert(item.qualified.clone()))
                })
            }
            TreeEvent::Copy(row) => {
                if let Some(r) = self.tree.row(row) {
                    ui.ctx().copy_text(r.item.qualified.clone());
                }
                None
            }
        }
    }
}

fn send(link: &Link, request: Request) {
    link.send(PgCmd::Load {
        ticket: request.ticket.get(),
        node: request.node,
    });
}

struct Rows<'a> {
    tree: &'a SchemaTree,
    p: &'a Palette,
}

impl TreeSource for Rows<'_> {
    fn len(&self) -> usize {
        self.tree.len()
    }

    fn row(&self, index: usize) -> Option<TreeRow<'_>> {
        let r = self.tree.row(index)?;
        let item = r.item;
        let label: Cow<'_, str> = match item.group {
            Some(group) => tr(group_name(group)).into(),
            None => item.name.as_str().into(),
        };
        let detail: Cow<'_, str> = match r.state {
            LoadState::Loading => tr(i18n::LOADING).into(),
            LoadState::Failed(e) => format!("× {}", tr(e.title)).into(),
            _ if item.kind == ObjectKind::Group => {
                r.children.map(number).unwrap_or_default().into()
            }
            _ if item.system => tr(i18n::SYSTEM).into(),
            _ => size_detail(item.rows, item.bytes)
                .map_or(Cow::Borrowed(item.detail.as_str()), Cow::Owned),
        };
        // Groups leave the column empty to line up with the rest of the names.
        let tag = tag(item.kind, self.p)
            .map_or((Cow::Borrowed(""), self.p.muted), |(text, color)| {
                (Cow::Borrowed(tr(text)), color)
            });
        Some(TreeRow {
            label,
            detail,
            tag: Some(tag),
            depth: r.depth,
            open: r.open,
        })
    }
}

/// `≈ 1,000 rows · 8.0 KB`
fn size_detail(rows: Option<f64>, bytes: Option<i64>) -> Option<String> {
    let rows = rows.map(|r| format!("≈ {} {}", number(r as usize), tr(i18n::APPROX_ROWS)));
    let bytes = bytes.map(|b| size_label(usize::try_from(b).unwrap_or(0)));
    match (rows, bytes) {
        (Some(r), Some(b)) => Some(format!("{r} · {b}")),
        (r, b) => r.or(b),
    }
}

fn group_name(group: GroupKind) -> Text {
    match group {
        GroupKind::Tables => i18n::TABLES_GROUP,
        GroupKind::Views => i18n::VIEWS_GROUP,
        GroupKind::MaterializedViews => i18n::MATVIEWS_GROUP,
        GroupKind::Functions => i18n::FUNCTIONS_GROUP,
        GroupKind::Sequences => i18n::SEQUENCES_GROUP,
        GroupKind::Types => i18n::TYPES_GROUP,
        GroupKind::Columns => i18n::COLUMNS_GROUP,
        GroupKind::Indexes => i18n::INDEXES_GROUP,
        GroupKind::Keys => i18n::KEYS_GROUP,
        GroupKind::Constraints => i18n::CONSTRAINTS_GROUP,
        GroupKind::Triggers => i18n::TRIGGERS_GROUP,
    }
}

fn tag(kind: ObjectKind, p: &Palette) -> Option<(Text, Color32)> {
    Some(match kind {
        ObjectKind::Group => return None,
        ObjectKind::Database => (i18n::TAG_DATABASE, p.accent_ink),
        ObjectKind::Schema => (i18n::TAG_SCHEMA, p.accent_ink),
        ObjectKind::Table | ObjectKind::PartitionedTable | ObjectKind::ForeignTable => {
            (i18n::TAG_TABLE, p.key)
        }
        ObjectKind::View => (i18n::TAG_VIEW, p.string),
        ObjectKind::MaterializedView => (i18n::TAG_MATVIEW, p.string),
        ObjectKind::Function => (i18n::TAG_FUNCTION, p.number),
        ObjectKind::Procedure => (i18n::TAG_PROCEDURE, p.number),
        ObjectKind::Aggregate => (i18n::TAG_AGGREGATE, p.number),
        ObjectKind::Sequence => (i18n::TAG_SEQUENCE, p.muted),
        ObjectKind::Type => (i18n::TAG_TYPE, p.muted),
        ObjectKind::Column => (i18n::TAG_COLUMN, p.muted),
        ObjectKind::Index => (i18n::TAG_INDEX, p.muted),
        ObjectKind::Key => (i18n::TAG_KEY, p.accent_ink),
        ObjectKind::Constraint => (i18n::TAG_CONSTRAINT, p.muted),
        ObjectKind::Trigger => (i18n::TAG_TRIGGER, p.muted),
    })
}
