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
use crate::widgets::controls;
use crate::widgets::icons;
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
    /// Row of the last right click, for its menu.
    menu_row: Option<usize>,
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
            menu_row: None,
        }
    }

    /// Starts again, for example when reconnecting.
    pub fn reset(&mut self, link: &Link) {
        self.list = ListState::default();
        self.menu_row = None;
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
                    ui.label(RichText::new(tr(i18n::EXPLORER)).font(crate::theme::semibold(13.5)));
                    if self.tree.is_loading() {
                        ui.add(Spinner::new().size(12.0));
                    }
                    {
                        let refresh = icons::icon_button(ui, &icons::REFRESH, tr(i18n::REFRESH))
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
                                controls::small_button(tr(i18n::VIEW_DATA)),
                            )
                            .on_hover_text(tr(i18n::VIEW_DATA_HELP))
                            .clicked()
                        {
                            action = data;
                        }
                        let ddl = selected.and_then(|i| i.ddl.clone());
                        if ui
                            .add_enabled(ddl.is_some(), controls::small_button("DDL"))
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
                                controls::small_button(tr(i18n::INSERT_NAME)),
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
                    ui.add(controls::small_button(tr(i18n::CLOSE))).clicked()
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
        if out.response.secondary_clicked() {
            self.menu_row = out.secondary;
        }
        if let Some(chosen) = self.context_menu(&out.response) {
            action = Some(chosen);
        }
        if action.is_some() {
            return action;
        }
        match out.event? {
            TreeEvent::Action(row) => data_action(self.tree.row(row)?.item),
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

    /// Right click on an object: its data, its DDL, or its name.
    fn context_menu(&mut self, response: &eframe::egui::Response) -> Option<ExplorerAction> {
        let item = self
            .menu_row
            .and_then(|row| self.tree.row(row))
            .map(|r| r.item)
            .filter(|i| i.kind != ObjectKind::Group)?;
        let mut action = None;
        controls::context_menu(response, |ui| {
            let data = data_action(item);
            if ui
                .add_enabled(
                    data.is_some(),
                    eframe::egui::Button::new(tr(i18n::OPEN_DATA)),
                )
                .clicked()
            {
                action = data;
                ui.close();
            }
            if ui
                .add_enabled(
                    item.ddl.is_some(),
                    eframe::egui::Button::new(tr(i18n::VIEW_DDL)),
                )
                .clicked()
            {
                action = item.ddl.clone().map(ExplorerAction::Ddl);
                ui.close();
            }
            ui.separator();
            if ui.button(tr(i18n::INSERT_IN_QUERY)).clicked() {
                action = Some(ExplorerAction::Insert(item.qualified.clone()));
                ui.close();
            }
            if ui.button(tr(i18n::COPY_KEY)).clicked() {
                ui.ctx().copy_text(item.qualified.clone());
                ui.close();
            }
        });
        action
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

    /// Tables and views open their data with a double click or Enter; the arrow expands them.
    fn opens(&self, index: usize) -> bool {
        self.tree.row(index).is_some_and(|r| has_rows(r.item.kind))
    }

    fn action(&self, index: usize) -> Option<Cow<'_, str>> {
        self.opens(index).then(|| tr(i18n::OPEN_DATA).into())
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

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, vec2};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::sync::Arc;
    use thunderdb_core::link::link;
    use thunderdb_postgres::catalog::Item;

    type State = (Explorer, Link, Vec<String>);

    fn item(kind: ObjectKind, name: &str, oid: u32) -> Item {
        Item {
            kind,
            name: name.into(),
            detail: String::new(),
            // Like in the catalog: only what expands has a node to load.
            node: kind.expands().then(|| NodeRef::Relation {
                database: "db".into(),
                oid,
                kind,
            }),
            group: None,
            children: Vec::new(),
            rows: None,
            bytes: None,
            qualified: format!("public.{name}"),
            system: false,
            ddl: Some(DdlRef {
                database: "db".into(),
                oid,
                kind,
            }),
        }
    }

    fn describe(action: ExplorerAction) -> String {
        match action {
            ExplorerAction::Insert(text) => format!("insert {text}"),
            ExplorerAction::Data { title, oid, .. } => format!("data {title} {oid}"),
            ExplorerAction::Ddl(object) => format!("ddl {}", object.oid),
        }
    }

    fn press(h: &mut Harness<'_, State>, at: Pos2, button: PointerButton, times: usize) {
        // Far enough from the previous click not to make it a double or triple click.
        h.run_steps(30);
        h.hover_at(at);
        h.run_steps(1);
        for _ in 0..times {
            for pressed in [true, false] {
                h.event(Event::PointerButton {
                    pos: at,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
                h.step();
            }
        }
        // Away from the row, so its button doesn't show beside the menu.
        if button == PointerButton::Secondary {
            h.hover_at(Pos2::new(10.0, 390.0));
        }
        h.run_steps(2);
    }

    fn last(h: &mut Harness<'_, State>) -> Option<String> {
        h.state_mut().2.pop()
    }

    /// A table opens its data with a double click, Enter, its button or its menu; the arrow expands it.
    #[test]
    fn tables_open_their_data_and_the_arrow_expands_them() {
        let (ui_link, _worker) = link(64, Arc::new(|| {}));
        let mut explorer = Explorer::new("nada".into());
        let request = explorer.tree.reset();
        explorer.loaded(
            &ui_link,
            request.ticket.get(),
            Ok(Loaded {
                children: vec![
                    item(ObjectKind::Table, "clientes", 7),
                    item(ObjectKind::Function, "calcular", 8),
                ],
                rows: None,
                bytes: None,
            }),
        );
        let mut h = Harness::builder()
            .with_size(vec2(420.0, 400.0))
            // Two clicks 0.25 s apart (the default step) are not a double click.
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(
                |ui, (explorer, link, actions): &mut State| {
                    crate::theme::install(ui.ctx());
                    if let Some(action) = explorer.ui(ui, link) {
                        actions.push(describe(action));
                    }
                },
                (explorer, ui_link, Vec::new()),
            );
        h.run_steps(2);

        // The table's row is the one that shows the button under the mouse; the function has none.
        let mut y = 0.0;
        while h.query_by_label(tr(i18n::OPEN_DATA)).is_none() {
            y += 2.0;
            assert!(y < 200.0, "the row's button never appeared");
            h.hover_at(Pos2::new(200.0, y));
            h.run_steps(2);
        }
        let row = Pos2::new(200.0, y + 4.0);
        h.hover_at(Pos2::new(200.0, y + 28.0));
        h.run_steps(2);
        assert!(h.query_by_label(tr(i18n::OPEN_DATA)).is_none());

        press(&mut h, row, PointerButton::Primary, 2);
        assert_eq!(last(&mut h).as_deref(), Some("data public.clientes 7"));
        assert_eq!(h.state().0.tree.row(0).and_then(|r| r.open), Some(false));

        h.key_press(Key::Enter);
        h.run_steps(2);
        assert_eq!(last(&mut h).as_deref(), Some("data public.clientes 7"));

        press(&mut h, Pos2::new(12.0, row.y), PointerButton::Primary, 1);
        assert_eq!(h.state().0.tree.row(0).and_then(|r| r.open), Some(true));
        assert!(h.state().2.is_empty());

        h.hover_at(row);
        h.run_steps(2);
        h.get_by_label(tr(i18n::OPEN_DATA)).click();
        h.run_steps(2);
        assert_eq!(last(&mut h).as_deref(), Some("data public.clientes 7"));

        // A function has no data: double click writes its name.
        let function = Pos2::new(200.0, row.y + 24.0);
        press(&mut h, function, PointerButton::Primary, 2);
        assert_eq!(last(&mut h).as_deref(), Some("insert public.calcular"));

        // The menu of the right click.
        press(&mut h, row, PointerButton::Secondary, 1);
        h.get_by_label(tr(i18n::VIEW_DDL)).click();
        h.run_steps(2);
        assert_eq!(last(&mut h).as_deref(), Some("ddl 7"));
        press(&mut h, row, PointerButton::Secondary, 1);
        h.get_by_label(tr(i18n::INSERT_IN_QUERY)).click();
        h.run_steps(2);
        assert_eq!(last(&mut h).as_deref(), Some("insert public.clientes"));
        press(&mut h, row, PointerButton::Secondary, 1);
        h.get_by_label(tr(i18n::OPEN_DATA)).click();
        h.run_steps(2);
        assert_eq!(last(&mut h).as_deref(), Some("data public.clientes 7"));
        // In a function's menu, "View data" does nothing.
        press(&mut h, function, PointerButton::Secondary, 1);
        h.get_by_label(tr(i18n::OPEN_DATA)).click();
        h.run_steps(2);
        assert!(h.state().2.is_empty());
    }
}
