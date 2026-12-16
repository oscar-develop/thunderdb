//! Explorer tree, without an interface: databases, collections and views, and indexes.
//!
//! Each node is loaded the first time it's expanded and it stays: that's the cache.

use std::collections::HashMap;

use thunderdb_core::UiError;
use thunderdb_core::tree::{FlatTree, NodeId};

/// What has to be read to know a node's children.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeRef {
    Databases,
    Database(String),
    Collection { database: String, name: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Database,
    Collection,
    View,
    TimeSeries,
    Index,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub kind: ItemKind,
    /// Size, number of documents or the index's fields.
    pub detail: String,
    /// `None` if it doesn't expand.
    pub node: Option<NodeRef>,
}

impl Item {
    /// Database and collection, if it's a collection or a view.
    pub fn collection(&self) -> Option<(&str, &str)> {
        match &self.node {
            Some(NodeRef::Collection { database, name }) => Some((database, name)),
            _ => None,
        }
    }

    pub fn database(&self) -> Option<&str> {
        match &self.node {
            Some(NodeRef::Database(d) | NodeRef::Collection { database: d, .. }) => Some(d),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum LoadState {
    #[default]
    Idle,
    Loading,
    Loaded,
    Failed(UiError),
}

#[derive(Debug)]
pub struct Node {
    pub item: Item,
    pub state: LoadState,
}

/// A load that has to be requested from the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub ticket: u64,
    pub node: NodeRef,
}

#[derive(Default)]
pub struct MongoTree {
    tree: FlatTree<Node>,
    pub root: LoadState,
    pending: HashMap<u64, Option<NodeId>>,
    next: u64,
}

pub struct RowView<'a> {
    pub item: &'a Item,
    pub state: &'a LoadState,
    pub depth: usize,
    pub open: Option<bool>,
}

impl MongoTree {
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

    pub fn is_loading(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn row(&self, row: usize) -> Option<RowView<'_>> {
        let id = self.tree.visible_at(row)?;
        let node = self.tree.data(id);
        Some(RowView {
            item: &node.item,
            state: &node.state,
            depth: self.tree.depth(id),
            open: node.item.node.is_some().then(|| self.tree.is_expanded(id)),
        })
    }

    /// Top-level row with that name.
    pub fn find_root(&self, name: &str) -> Option<usize> {
        (0..self.len()).find(|&i| {
            self.row(i)
                .is_some_and(|r| r.depth == 0 && r.item.name == name)
        })
    }

    pub fn toggle(&mut self, row: usize) -> Option<Request> {
        let id = self.tree.visible_at(row)?;
        let node_ref = self.tree.data(id).item.node.clone()?;
        let open = !self.tree.is_expanded(id);
        self.tree.set_expanded(id, open);
        let needs = open
            && matches!(
                self.tree.data(id).state,
                LoadState::Idle | LoadState::Failed(_)
            );
        if needs {
            self.tree.data_mut(id).state = LoadState::Loading;
            return Some(self.request(Some(id), node_ref));
        }
        None
    }

    /// Reads a row again (or its parent, if it doesn't expand). Without a row, everything.
    pub fn refresh(&mut self, row: Option<usize>) -> Request {
        let mut target = row.and_then(|r| self.tree.visible_at(r));
        while let Some(id) = target
            && self.tree.data(id).item.node.is_none()
        {
            target = self.tree.parent(id);
        }
        let Some(id) = target else {
            return self.reset();
        };
        let Some(node_ref) = self.tree.data(id).item.node.clone() else {
            return self.reset();
        };
        self.tree.clear_children(id);
        self.tree.set_expanded(id, true);
        self.tree.data_mut(id).state = LoadState::Loading;
        self.request(Some(id), node_ref)
    }

    pub fn loaded(&mut self, ticket: u64, result: Result<Vec<Item>, UiError>) {
        let Some(target) = self.pending.remove(&ticket) else {
            return;
        };
        match (target, result) {
            (None, Ok(items)) => {
                self.root = LoadState::Loaded;
                self.insert(None, items);
            }
            (None, Err(e)) => self.root = LoadState::Failed(e),
            (Some(id), Ok(items)) => {
                self.tree.clear_children(id);
                self.tree.data_mut(id).state = LoadState::Loaded;
                self.insert(Some(id), items);
            }
            (Some(id), Err(e)) => {
                self.tree.data_mut(id).state = LoadState::Failed(e);
                self.tree.set_expanded(id, false);
            }
        }
    }

    /// Names of the databases read.
    pub fn databases(&self) -> Vec<String> {
        (0..self.len())
            .filter_map(|i| self.row(i))
            .filter(|r| r.depth == 0)
            .map(|r| r.item.name.clone())
            .collect()
    }

    fn insert(&mut self, parent: Option<NodeId>, items: Vec<Item>) {
        let nodes = items.into_iter().map(|item| Node {
            item,
            state: LoadState::Idle,
        });
        self.tree.extend(parent, nodes);
    }

    fn request(&mut self, target: Option<NodeId>, node: NodeRef) -> Request {
        self.next += 1;
        self.pending.insert(self.next, target);
        Request {
            ticket: self.next,
            node,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database(name: &str) -> Item {
        Item {
            name: name.into(),
            kind: ItemKind::Database,
            detail: String::new(),
            node: Some(NodeRef::Database(name.into())),
        }
    }

    #[test]
    fn loads_on_demand_and_refreshes() {
        let mut tree = MongoTree::default();
        let first = tree.reset();
        assert_eq!(first.node, NodeRef::Databases);
        tree.loaded(
            first.ticket,
            Ok(vec![database("admin"), database("tienda")]),
        );
        assert_eq!(tree.databases(), ["admin", "tienda"]);
        let row = tree.find_root("tienda").unwrap();
        let load = tree.toggle(row).unwrap();
        assert_eq!(load.node, NodeRef::Database("tienda".into()));
        let collection = Item {
            name: "pedidos".into(),
            kind: ItemKind::Collection,
            detail: "3".into(),
            node: Some(NodeRef::Collection {
                database: "tienda".into(),
                name: "pedidos".into(),
            }),
        };
        tree.loaded(load.ticket, Ok(vec![collection]));
        assert_eq!(tree.len(), 3);
        assert_eq!(
            tree.row(2).unwrap().item.collection(),
            Some(("tienda", "pedidos"))
        );
        // Collapsing doesn't load again; expanding again doesn't either.
        assert!(tree.toggle(row).is_none());
        assert_eq!(tree.len(), 2);
        assert!(tree.toggle(row).is_none());
        assert_eq!(tree.len(), 3);
        // Refreshing the collection reads it again.
        let again = tree.refresh(Some(2));
        assert!(matches!(again.node, NodeRef::Collection { .. }));
        // A reply that's no longer expected is dropped.
        tree.loaded(999, Ok(vec![]));
        tree.loaded(
            again.ticket,
            Err(UiError::new(crate::conn::COMMAND_FAILED, "x")),
        );
        assert!(matches!(tree.row(2).unwrap().state, LoadState::Failed(_)));
    }
}
