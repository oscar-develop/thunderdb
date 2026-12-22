//! Components gallery with a million synthetic items (`--gallery`).
//!
//! Used to review the shared components without a server and to measure their performance. It follows
//! the same pattern as a real module: the heavy data is prepared by a task and arrives through the
//! event channel.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Frame, Id, Panel, Ui};
use thunderdb_core::history::History;
use thunderdb_core::link::{Poll, UiLink, WorkerLink, link};
use thunderdb_core::module::{ConnectionKind, Icon, ProfileSchema};
use thunderdb_core::secrets::Secret;
use thunderdb_core::tree::FlatTree;
use thunderdb_core::value::ValueDoc;
use thunderdb_core::{Module, ModuleId, Profile};

use crate::i18n::{self, tr};
use crate::registry::{AppCx, ConnStatus, ConnectionView, ModuleUi};
use crate::theme::{self, palette};
use crate::widgets::confirm::Confirm;
use crate::widgets::console::{Console, LineKind};
use crate::widgets::controls;
use crate::widgets::editor::{CodeEditor, highlight_json};
use crate::widgets::list::{ListSpec, ListState, paint_line};
use crate::widgets::table::{Cell, CellKind, Column, Sort, TableEvent, TableSource, TableState};
use crate::widgets::tree_view::{TreeEvent, TreeRow, TreeSource, tree_view};
use crate::widgets::value_view::ValueViewer;

pub const ID: ModuleId = ModuleId::new("gallery");
const ROWS: usize = 1_000_000;
const COLUMNS: usize = 30;

struct GalleryModule;

static SCHEMA: ProfileSchema = ProfileSchema { fields: &[] };

impl Module for GalleryModule {
    fn id(&self) -> ModuleId {
        ID
    }

    fn name(&self) -> &'static str {
        "Componentes"
    }

    fn icon(&self) -> Icon {
        Icon {
            strokes: &[
                &[
                    (4.0, 4.0),
                    (10.0, 4.0),
                    (10.0, 10.0),
                    (4.0, 10.0),
                    (4.0, 4.0),
                ],
                &[
                    (14.0, 4.0),
                    (20.0, 4.0),
                    (20.0, 10.0),
                    (14.0, 10.0),
                    (14.0, 4.0),
                ],
                &[
                    (4.0, 14.0),
                    (10.0, 14.0),
                    (10.0, 20.0),
                    (4.0, 20.0),
                    (4.0, 14.0),
                ],
                &[(14.0, 17.0), (20.0, 17.0)],
                &[(17.0, 14.0), (17.0, 20.0)],
            ],
        }
    }

    fn connection_kind(&self) -> ConnectionKind {
        ConnectionKind::Folder
    }

    fn profile_schema(&self) -> &'static ProfileSchema {
        &SCHEMA
    }

    fn summary(&self, _profile: &Profile) -> String {
        "1.000.000".into()
    }
}

pub struct GalleryUi {
    /// Component shown on opening.
    pub scene: Scene,
}

impl ModuleUi for GalleryUi {
    fn module(&self) -> &dyn Module {
        &GalleryModule
    }

    fn open(
        &self,
        _profile: &Profile,
        _secrets: HashMap<String, Secret>,
        cx: &AppCx,
    ) -> Box<dyn ConnectionView> {
        let mut gallery = Gallery::new(cx);
        gallery.scene = self.scene;
        Box::new(gallery)
    }
}

enum Cmd {
    Build,
}

enum Evt {
    Tree(FlatTree<Node>),
    Value(Arc<ValueDoc>),
}

enum Node {
    Branch(String, usize),
    Leaf(u32),
}

impl TreeSource for FlatTree<Node> {
    fn len(&self) -> usize {
        self.visible_len()
    }

    fn row(&self, index: usize) -> Option<TreeRow<'_>> {
        let node = self.visible_at(index)?;
        let (label, detail, branch) = match self.data(node) {
            Node::Branch(name, count) => (name.into(), count.to_string().into(), true),
            Node::Leaf(n) => (format!("key-{n:07}").into(), "string".into(), false),
        };
        Some(TreeRow {
            label,
            detail,
            tag: None,
            depth: self.depth(node),
            open: branch.then(|| self.is_expanded(node)),
        })
    }
}

async fn run(mut worker: WorkerLink<Cmd, Evt>) {
    let out = worker.emitter();
    while let Some(request) = worker.recv().await {
        match request.cmd {
            Cmd::Build => {
                let built = tokio::task::spawn_blocking(|| (build_tree(), build_value())).await;
                let Ok((tree, value)) = built else { continue };
                if out.send(request.id, Evt::Value(value)).await.is_err()
                    || out.send(request.id, Evt::Tree(tree)).await.is_err()
                {
                    return;
                }
            }
        }
    }
}

/// 10 × 1,000 × 100 leaves: a million final nodes.
fn build_tree() -> FlatTree<Node> {
    const ROOTS: [&str; 10] = [
        "app", "cache", "queue", "event", "feature", "log", "metric", "order", "session", "user",
    ];
    let mut tree = FlatTree::default();
    let roots = tree.extend(None, ROOTS.map(|r| Node::Branch(r.into(), 100_000)));
    let mut next = 0u32;
    for root in &roots {
        let groups = tree.extend(
            Some(*root),
            (0..1000).map(|g| Node::Branch(g.to_string(), 100)),
        );
        for group in groups {
            tree.extend(Some(group), (next..next + 100).map(Node::Leaf));
            next += 100;
        }
    }
    tree
}

fn build_value() -> Arc<ValueDoc> {
    let items: Vec<String> = (0..20_000)
        .map(|i| {
            format!(
                r#"{{"id":{i},"nombre":"Pedido {i}","total":{}.50,"pagado":{},"líneas":[1,2,3],"nota":null}}"#,
                i * 7 % 1000,
                i % 3 == 0
            )
        })
        .collect();
    let text = format!("[{}]", items.join(","));
    Arc::new(ValueDoc::new(text.into_bytes().into()))
}

/// Rows computed on the fly with the types that are hardest to show well.
struct Synthetic {
    sort: Option<Sort>,
}

impl TableSource for Synthetic {
    fn rows(&self) -> usize {
        ROWS
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let row = match self.sort {
            Some(Sort {
                descending: true, ..
            }) => ROWS - 1 - row,
            _ => row,
        };
        let seed = row.wrapping_mul(2_654_435_761).wrapping_add(column * 977);
        let (text, kind) = match column % 6 {
            0 => (Cow::Owned((row + 1).to_string()), CellKind::Number),
            1 => (
                Cow::Owned(format!("cliente-{:05}", seed % 99_991)),
                CellKind::Text,
            ),
            2 if seed % 5 == 0 => (Cow::Borrowed("NULL"), CellKind::Null),
            2 => (
                Cow::Owned(format!("{}.{:02}", seed % 10_000, seed % 100)),
                CellKind::Number,
            ),
            3 => (
                Cow::Owned(format!(
                    "2026-{:02}-{:02} {:02}:{:02}:07+01",
                    seed % 12 + 1,
                    seed % 28 + 1,
                    seed % 24,
                    seed % 60
                )),
                CellKind::Text,
            ),
            4 => (
                Cow::Owned(format!(r#"{{"estado": "ok", "intentos": {}}}"#, seed % 9)),
                CellKind::Text,
            ),
            _ => (Cow::Borrowed("line one\nline two"), CellKind::Text),
        };
        Cell { text, kind }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scene {
    Table,
    List,
    Tree,
    Value,
    Editor,
    Console,
}

pub const SCENES: [(Scene, &str); 6] = [
    (Scene::Table, "Table"),
    (Scene::List, "List"),
    (Scene::Tree, "Tree"),
    (Scene::Value, "Value"),
    (Scene::Editor, "Editor"),
    (Scene::Console, "Console"),
];

pub struct Gallery {
    link: UiLink<Cmd, Evt>,
    pub scene: Scene,
    columns: Vec<Column>,
    source: Synthetic,
    pub table: TableState,
    pub list: ListState,
    tree: Option<FlatTree<Node>>,
    pub tree_state: ListState,
    value: ValueViewer,
    editor: CodeEditor,
    pub console: Console,
    history: History,
    confirm: Option<Confirm>,
}

impl Gallery {
    pub fn new(cx: &AppCx) -> Self {
        let (ui, worker) = link(8, Arc::clone(&cx.waker));
        cx.runtime.spawn(run(worker));
        ui.send(Cmd::Build);
        let columns = (0..COLUMNS)
            .map(|i| {
                let (name, kind, width) = [
                    ("id", "bigint", 100.0),
                    ("cliente", "text", 140.0),
                    ("importe", "numeric(10,2)", 110.0),
                    ("creado", "timestamptz", 200.0),
                    ("datos", "jsonb", 240.0),
                    ("notas", "text", 160.0),
                ][i % 6];
                Column {
                    title: if i < 6 {
                        name.into()
                    } else {
                        format!("{name}_{}", i / 6 + 1)
                    },
                    detail: kind.into(),
                    width,
                    align_right: matches!(i % 6, 0 | 2),
                }
            })
            .collect();
        let mut console = Console::default();
        console.push(LineKind::Input, "> HGETALL user:42");
        console.push(
            LineKind::Output,
            "1) \"nombre\"\n2) \"Ada\"\n3) \"visto\"\n4) (nil)",
        );
        console.push(
            LineKind::Error,
            "(error) WRONGTYPE Operation against a key holding the wrong kind of value",
        );
        Self {
            link: ui,
            scene: Scene::Table,
            columns,
            source: Synthetic { sort: None },
            table: TableState::default(),
            list: ListState::default(),
            tree: None,
            tree_state: ListState::default(),
            value: ValueViewer::default(),
            editor: CodeEditor::new(
                "{\n  \"name\": \"ThunderDB\",\n  \"modules\": [\"redis\", \"postgres\"],\n  \"version\": 0.1,\n  \"stable\": false\n}\n"
                    .into(),
                highlight_json,
            ),
            console,
            history: History::default(),
            confirm: None,
        }
    }

    /// Expands the whole tree, to measure it with the million rows in view.
    pub fn expand_all(&mut self) -> bool {
        let Some(tree) = &mut self.tree else {
            return false;
        };
        let mut row = 0;
        // Bottom up: opening the groups first makes each root get inserted in one go.
        while let Some(root) = tree.visible_at(row) {
            for group in tree.children(root).to_vec() {
                tree.set_expanded(group, true);
            }
            row += 1;
        }
        for row in (0..row).rev() {
            if let Some(root) = tree.visible_at(row) {
                tree.set_expanded(root, true);
            }
        }
        true
    }

    fn body(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        match self.scene {
            Scene::Table => {
                let event = self.table.show(
                    ui,
                    Id::unique("gallery-table"),
                    &mut self.columns,
                    self.source.sort,
                    &self.source,
                );
                match event {
                    Some(TableEvent::Sort(column)) => {
                        let descending = self
                            .source
                            .sort
                            .is_some_and(|s| s.column == column && !s.descending);
                        self.source.sort = Some(Sort { column, descending });
                    }
                    Some(TableEvent::Open { row, column }) => {
                        let text = self.source.cell(row, column).text.into_owned();
                        self.value
                            .set(Arc::new(ValueDoc::new(text.into_bytes().into())));
                        self.scene = Scene::Value;
                    }
                    Some(TableEvent::CellMenu { .. } | TableEvent::HeaderMenu { .. }) | None => {}
                }
            }
            Scene::List => {
                let spec = ListSpec::fill(ui, 22.0, ROWS);
                self.list.show(
                    ui,
                    Id::unique("gallery-list"),
                    &spec,
                    |painter, view, row| {
                        let rect = view.row_rect(row).shrink2(egui::vec2(10.0, 0.0));
                        let key = format!("session:{}:{:06}", row % 97, row);
                        paint_line(painter, rect, &key, theme::mono(), p.ink, false);
                    },
                );
            }
            Scene::Tree => {
                let Some(tree) = &mut self.tree else {
                    ui.weak(tr(i18n::LOADING));
                    return;
                };
                let id = Id::unique("gallery-tree");
                let out = tree_view(ui, id, &mut self.tree_state, &*tree);
                if let Some(TreeEvent::Toggle(row)) = out.event
                    && let Some(node) = tree.visible_at(row)
                {
                    let open = tree.is_expanded(node);
                    tree.set_expanded(node, !open);
                }
            }
            Scene::Value => self.value.show(ui, Id::unique("gallery-value")),
            Scene::Editor => {
                self.editor.show(ui, Id::unique("gallery-editor"));
            }
            Scene::Console => {
                let typed =
                    self.console
                        .show(ui, Id::unique("gallery-console"), ">", &self.history, false);
                if let Some(command) = typed {
                    self.history.push(&command, 1000);
                    self.console.push(LineKind::Input, &format!("> {command}"));
                    self.console.push(LineKind::Output, "OK");
                }
            }
        }
    }
}

impl ConnectionView for Gallery {
    fn poll(&mut self, budget: Duration) -> bool {
        let Self {
            link, tree, value, ..
        } = self;
        let state = link.poll(budget, |event| match event.body {
            Evt::Tree(t) => *tree = Some(t),
            Evt::Value(v) => value.set(v),
        });
        state == Poll::More
    }

    fn ui(&mut self, ui: &mut Ui) {
        Panel::top("gallery-scenes")
            .frame(Frame::new().inner_margin(6.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let scenes = SCENES.map(|(scene, name)| (scene, name));
                    controls::segmented(ui, "scene", &mut self.scene, &scenes);
                    ui.separator();
                    if ui.button("Dangerous action…").clicked() {
                        self.confirm = Some(
                            Confirm::new(
                                "Empty the database?",
                                "Deletes every key. It can't be undone.",
                                "Empty",
                            )
                            .code("FLUSHDB")
                            .type_to_confirm("production"),
                        );
                    }
                });
            });
        self.body(ui);
        if let Some(confirm) = &mut self.confirm
            && confirm.show(ui.ctx()).is_some()
        {
            self.confirm = None;
        }
    }

    fn status(&self) -> ConnStatus {
        if self.tree.is_some() {
            ConnStatus::Connected
        } else {
            ConnStatus::Busy
        }
    }
}
