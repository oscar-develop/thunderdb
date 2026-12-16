//! Tree of the schema explorer, without an interface.
//!
//! Each node is loaded the first time it's expanded and stays in memory: that's the cache. Refreshing
//! a node reads it again; refreshing without a node starts again from the list of databases.

use std::collections::HashMap;

use thunderdb_core::UiError;
use thunderdb_core::tree::{FlatTree, NodeId};

use crate::catalog::{Item, Loaded, NodeRef, ObjectKind};

#[derive(Clone, Debug, Default, PartialEq)]
pub enum LoadState {
    /// It has never been expanded yet.
    #[default]
    Idle,
    Loading,
    Loaded,
    Failed(UiError),
}

#[derive(Debug)]
pub struct Node {
    /// No children: they're in the tree.
    pub item: Item,
    pub state: LoadState,
}

/// Identifies a requested load, to put its reply in its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ticket(u64);

impl Ticket {
    pub fn get(self) -> u64 {
        self.0
    }

    pub fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

/// A load that has to be requested from the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub ticket: Ticket,
    pub node: NodeRef,
}

#[derive(Default)]
pub struct SchemaTree {
    tree: FlatTree<Node>,
    /// State of the list of databases, which isn't a node.
    pub root: LoadState,
    pending: HashMap<Ticket, Option<NodeId>>,
    next: u64,
}

/// What's needed to draw a row.
pub struct RowView<'a> {
    pub item: &'a Item,
    pub state: &'a LoadState,
    pub depth: usize,
    /// `Some` if it can be expanded.
    pub open: Option<bool>,
    /// Number of children, if already known.
    pub children: Option<usize>,
}

impl SchemaTree {
    /// Starts again: asks for the list of databases.
    pub fn reset(&mut self) -> Request {
        self.tree.clear();
        self.pending.clear();
        self.root = LoadState::Loading;
        self.request(None, NodeRef::Databases)
    }

    pub fn len(&self) -> usize {
        self.tree.visible_len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn row(&self, row: usize) -> Option<RowView<'_>> {
        let id = self.tree.visible_at(row)?;
        let node = self.tree.data(id);
        let loaded = node.state == LoadState::Loaded || node.item.kind == ObjectKind::Group;
        Some(RowView {
            item: &node.item,
            state: &node.state,
            depth: self.tree.depth(id),
            open: self.expands(id).then(|| self.tree.is_expanded(id)),
            children: loaded.then(|| self.tree.children(id).len()),
        })
    }

    /// Row of the first direct child of `parent` (or of the root) with that name.
    pub fn find(&self, parent: Option<usize>, name: &str) -> Option<usize> {
        let start = parent.map_or(0, |p| p + 1);
        let depth = parent.and_then(|p| self.row(p)).map_or(0, |r| r.depth + 1);
        (start..self.len())
            .map_while(|i| self.row(i).filter(|r| r.depth >= depth).map(|r| (i, r)))
            .find(|(_, r)| r.depth == depth && r.item.name == name)
            .map(|(i, _)| i)
    }

    /// Expands or collapses a row. Returns the load to request, if needed.
    pub fn toggle(&mut self, row: usize) -> Option<Request> {
        let id = self.tree.visible_at(row)?;
        if !self.expands(id) {
            return None;
        }
        let open = !self.tree.is_expanded(id);
        self.tree.set_expanded(id, open);
        let node = self.tree.data(id);
        let needs_load = open && matches!(node.state, LoadState::Idle | LoadState::Failed(_));
        if needs_load && let Some(node_ref) = node.item.node.clone() {
            self.tree.data_mut(id).state = LoadState::Loading;
            return Some(self.request(Some(id), node_ref));
        }
        None
    }

    /// Reads a row again (or, in a group, its parent). Without a row, the whole tree.
    pub fn refresh(&mut self, row: Option<usize>) -> Request {
        let mut target = row.and_then(|r| self.tree.visible_at(r));
        // A group isn't loaded on its own: its parent brings it.
        while let Some(id) = target
            && self.tree.data(id).item.node.is_none()
        {
            target = self.tree.parent(id);
        }
        let Some(id) = target else {
            return self.reset();
        };
        let node_ref = self
            .tree
            .data(id)
            .item
            .node
            .clone()
            .unwrap_or(NodeRef::Databases);
        self.tree.clear_children(id);
        self.tree.set_expanded(id, true);
        self.tree.data_mut(id).state = LoadState::Loading;
        self.request(Some(id), node_ref)
    }

    /// Places a load's reply. Those of nodes that no longer exist are dropped.
    pub fn loaded(&mut self, ticket: Ticket, result: Result<Loaded, UiError>) {
        let Some(target) = self.pending.remove(&ticket) else {
            return;
        };
        match (target, result) {
            (None, Ok(loaded)) => {
                self.root = LoadState::Loaded;
                self.insert(None, loaded.children);
            }
            (None, Err(e)) => self.root = LoadState::Failed(e),
            (Some(id), Ok(loaded)) => {
                self.tree.clear_children(id);
                let node = self.tree.data_mut(id);
                node.state = LoadState::Loaded;
                node.item.rows = loaded.rows.or(node.item.rows);
                node.item.bytes = loaded.bytes.or(node.item.bytes);
                self.insert(Some(id), loaded.children);
            }
            (Some(id), Err(e)) => {
                self.tree.data_mut(id).state = LoadState::Failed(e);
                self.tree.set_expanded(id, false);
            }
        }
    }

    pub fn is_loading(&self) -> bool {
        !self.pending.is_empty()
    }

    fn insert(&mut self, parent: Option<NodeId>, items: Vec<Item>) {
        // Empty groups aren't shown.
        let items: Vec<Item> = items
            .into_iter()
            .filter(|i| i.kind != ObjectKind::Group || !i.children.is_empty())
            .collect();
        let mut grandchildren = Vec::with_capacity(items.len());
        let nodes = items.into_iter().map(|mut item| {
            grandchildren.push(std::mem::take(&mut item.children));
            Node {
                item,
                state: LoadState::Idle,
            }
        });
        let nodes: Vec<Node> = nodes.collect();
        let ids = self.tree.extend(parent, nodes);
        for (id, children) in ids.into_iter().zip(grandchildren) {
            if !children.is_empty() {
                self.insert(Some(id), children);
            }
        }
    }

    fn expands(&self, id: NodeId) -> bool {
        let item = &self.tree.data(id).item;
        if item.kind == ObjectKind::Group {
            !self.tree.children(id).is_empty()
        } else {
            item.node.is_some()
        }
    }

    fn request(&mut self, target: Option<NodeId>, node: NodeRef) -> Request {
        let ticket = Ticket(self.next);
        self.next += 1;
        // A previous load of the same node no longer has any effect.
        self.pending.retain(|_, t| *t != target);
        self.pending.insert(ticket, target);
        Request { ticket, node }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::GroupKind;

    fn item(kind: ObjectKind, name: &str, node: Option<NodeRef>) -> Item {
        Item {
            kind,
            name: name.into(),
            detail: String::new(),
            node,
            group: None,
            children: Vec::new(),
            rows: None,
            bytes: None,
            qualified: name.into(),
            system: false,
            ddl: None,
        }
    }

    fn loaded(children: Vec<Item>) -> Result<Loaded, UiError> {
        Ok(Loaded {
            children,
            rows: None,
            bytes: Some(8192),
        })
    }

    fn names(tree: &SchemaTree) -> Vec<String> {
        (0..tree.len())
            .map(|i| {
                let r = tree.row(i).unwrap();
                format!("{}{}", " ".repeat(r.depth), r.item.name)
            })
            .collect()
    }

    #[test]
    fn loads_lazily_and_caches() {
        let mut tree = SchemaTree::default();
        let first = tree.reset();
        assert_eq!(first.node, NodeRef::Databases);
        tree.loaded(
            first.ticket,
            loaded(vec![
                item(
                    ObjectKind::Database,
                    "app",
                    Some(NodeRef::Database("app".into())),
                ),
                item(
                    ObjectKind::Database,
                    "otra",
                    Some(NodeRef::Database("otra".into())),
                ),
            ]),
        );
        assert_eq!(names(&tree), ["app", "otra"]);

        let request = tree.toggle(0).unwrap();
        assert_eq!(request.node, NodeRef::Database("app".into()));
        assert_eq!(tree.row(0).unwrap().state, &LoadState::Loading);
        let schema = NodeRef::Schema {
            database: "app".into(),
            schema: "public".into(),
        };
        tree.loaded(
            request.ticket,
            loaded(vec![item(ObjectKind::Schema, "public", Some(schema))]),
        );
        assert_eq!(names(&tree), ["app", " public", "otra"]);

        // Collapsing and expanding again doesn't request anything again.
        assert!(tree.toggle(0).is_none());
        assert!(tree.toggle(0).is_none());
        assert_eq!(names(&tree), ["app", " public", "otra"]);
        assert_eq!(tree.find(None, "otra"), Some(2));
        assert_eq!(tree.find(Some(0), "public"), Some(1));
    }

    #[test]
    fn groups_come_with_their_children_and_empty_ones_hide() {
        let mut tree = SchemaTree::default();
        let first = tree.reset();
        let table = NodeRef::Relation {
            database: "app".into(),
            oid: 1,
            kind: ObjectKind::Table,
        };
        tree.loaded(
            first.ticket,
            loaded(vec![item(ObjectKind::Table, "t", Some(table))]),
        );
        let request = tree.toggle(0).unwrap();
        let mut columns = item(ObjectKind::Group, "", None);
        columns.group = Some(GroupKind::Columns);
        columns.children = vec![item(ObjectKind::Column, "id", None)];
        let mut empty = item(ObjectKind::Group, "", None);
        empty.group = Some(GroupKind::Triggers);
        tree.loaded(request.ticket, loaded(vec![columns, empty]));
        assert_eq!(names(&tree), ["t", " "]);
        assert_eq!(tree.row(0).unwrap().item.bytes, Some(8192));
        assert_eq!(tree.row(1).unwrap().children, Some(1));
        assert!(tree.toggle(1).is_none());
        assert_eq!(names(&tree), ["t", " ", "  id"]);

        // Refreshing a group reads the table again.
        let again = tree.refresh(Some(1));
        assert_eq!(
            again.node,
            NodeRef::Relation {
                database: "app".into(),
                oid: 1,
                kind: ObjectKind::Table,
            }
        );
        assert_eq!(names(&tree), ["t"]);
    }

    #[test]
    fn stale_and_failed_loads() {
        let mut tree = SchemaTree::default();
        let first = tree.reset();
        tree.loaded(
            first.ticket,
            loaded(vec![item(
                ObjectKind::Database,
                "app",
                Some(NodeRef::Database("app".into())),
            )]),
        );
        let old = tree.toggle(0).unwrap();
        // Refreshing before the reply arrives: the old one is dropped.
        let new = tree.refresh(Some(0));
        tree.loaded(
            old.ticket,
            loaded(vec![item(ObjectKind::Schema, "vieja", None)]),
        );
        assert_eq!(names(&tree), ["app"]);
        tree.loaded(
            new.ticket,
            Err(UiError::new(crate::conn::CONNECT_FAILED, "no")),
        );
        assert!(matches!(tree.row(0).unwrap().state, LoadState::Failed(_)));
        assert_eq!(tree.row(0).unwrap().open, Some(false));
        // Expanding again retries it.
        assert!(tree.toggle(0).is_some());
        assert!(tree.is_loading());
    }
}
