//! Tree with a flat list of visible nodes.
//!
//! Drawing row N is immediate even with millions of nodes: expanding or collapsing only cuts
//! or inserts a stretch of the list, without walking the rest of the tree.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u32);

#[derive(Debug)]
struct Node<T> {
    data: T,
    depth: u16,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
    expanded: bool,
}

#[derive(Debug)]
pub struct FlatTree<T> {
    nodes: Vec<Node<T>>,
    /// Deleted nodes that can be reused.
    free: Vec<NodeId>,
    visible: Vec<NodeId>,
}

impl<T> Default for FlatTree<T> {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            free: Vec::new(),
            visible: Vec::new(),
        }
    }
}

impl<T> FlatTree<T> {
    /// Appends children at the end of `parent` (or at the root) and returns their ids.
    pub fn extend(
        &mut self,
        parent: Option<NodeId>,
        items: impl IntoIterator<Item = T>,
    ) -> Vec<NodeId> {
        let depth = parent.map_or(0, |p| self.node(p).depth + 1);
        let ids: Vec<NodeId> = items
            .into_iter()
            .map(|data| {
                self.alloc(Node {
                    data,
                    depth,
                    parent,
                    children: Vec::new(),
                    expanded: false,
                })
            })
            .collect();
        match parent {
            None => self.visible.extend_from_slice(&ids),
            Some(parent) => {
                if self.node(parent).expanded
                    && let Some(at) = self.position(parent)
                {
                    let end = self.subtree_end(at);
                    self.visible.splice(end..end, ids.iter().copied());
                }
                self.node_mut(parent).children.extend_from_slice(&ids);
            }
        }
        ids
    }

    /// Removes all of a node's children, for example to load them again.
    pub fn clear_children(&mut self, id: NodeId) {
        if let Some(at) = self.position(id) {
            let end = self.subtree_end(at);
            self.visible.drain(at + 1..end);
        }
        let mut stack = std::mem::take(&mut self.node_mut(id).children);
        while let Some(child) = stack.pop() {
            stack.append(&mut self.node_mut(child).children);
            self.free.push(child);
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn set_expanded(&mut self, id: NodeId, expanded: bool) {
        if self.node(id).expanded == expanded {
            return;
        }
        self.node_mut(id).expanded = expanded;
        // If it is inside a collapsed branch, it will show when that branch is expanded.
        let Some(at) = self.position(id) else { return };
        if expanded {
            let mut shown = Vec::new();
            self.collect_visible(id, &mut shown);
            self.visible.splice(at + 1..at + 1, shown);
        } else {
            let end = self.subtree_end(at);
            self.visible.drain(at + 1..end);
        }
    }

    pub fn visible_len(&self) -> usize {
        self.visible.len()
    }

    pub fn visible_at(&self, row: usize) -> Option<NodeId> {
        self.visible.get(row).copied()
    }

    /// A node's row, if it is visible.
    pub fn position(&self, id: NodeId) -> Option<usize> {
        self.visible.iter().position(|v| *v == id)
    }

    pub fn data(&self, id: NodeId) -> &T {
        &self.node(id).data
    }

    pub fn data_mut(&mut self, id: NodeId) -> &mut T {
        &mut self.node_mut(id).data
    }

    pub fn depth(&self, id: NodeId) -> usize {
        self.node(id).depth.into()
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).parent
    }

    pub fn children(&self, id: NodeId) -> &[NodeId] {
        &self.node(id).children
    }

    pub fn is_expanded(&self, id: NodeId) -> bool {
        self.node(id).expanded
    }

    fn alloc(&mut self, node: Node<T>) -> NodeId {
        if let Some(id) = self.free.pop() {
            self.nodes[id.0 as usize] = node;
            return id;
        }
        // 2^32 nodes don't fit in memory: in practice the index cannot overflow.
        let id = NodeId(u32::try_from(self.nodes.len()).unwrap_or(u32::MAX));
        self.nodes.push(node);
        id
    }

    fn node(&self, id: NodeId) -> &Node<T> {
        &self.nodes[id.0 as usize]
    }

    fn node_mut(&mut self, id: NodeId) -> &mut Node<T> {
        &mut self.nodes[id.0 as usize]
    }

    /// First row after the branch that starts at `at`.
    fn subtree_end(&self, at: usize) -> usize {
        let depth = self.node(self.visible[at]).depth;
        self.visible[at + 1..]
            .iter()
            .position(|id| self.node(*id).depth <= depth)
            .map_or(self.visible.len(), |n| at + 1 + n)
    }

    fn collect_visible(&self, id: NodeId, out: &mut Vec<NodeId>) {
        // Our own stack: the depth depends on the user's data.
        let mut stack: Vec<_> = self.node(id).children.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            out.push(id);
            let node = self.node(id);
            if node.expanded {
                stack.extend(node.children.iter().rev());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(t: &FlatTree<&'static str>) -> Vec<&'static str> {
        (0..t.visible_len())
            .map(|i| *t.data(t.visible_at(i).unwrap()))
            .collect()
    }

    #[test]
    fn expand_collapse_and_grow() {
        let mut t = FlatTree::default();
        let root = t.extend(None, ["a", "b"]);
        let kids = t.extend(Some(root[0]), ["a1", "a2"]);
        t.extend(Some(kids[0]), ["a1x"]);
        assert_eq!(shown(&t), ["a", "b"]);

        // Expanding a hidden branch changes nothing until its parent is opened.
        t.set_expanded(kids[0], true);
        assert_eq!(shown(&t), ["a", "b"]);
        t.set_expanded(root[0], true);
        assert_eq!(shown(&t), ["a", "a1", "a1x", "a2", "b"]);

        // New children appear at the end of their branch, not of the list.
        t.extend(Some(kids[0]), ["a1y"]);
        t.extend(Some(root[0]), ["a3"]);
        assert_eq!(shown(&t), ["a", "a1", "a1x", "a1y", "a2", "a3", "b"]);
        assert_eq!(t.depth(kids[0]), 1);

        t.set_expanded(root[0], false);
        assert_eq!(shown(&t), ["a", "b"]);
        t.set_expanded(root[0], true);
        assert_eq!(shown(&t), ["a", "a1", "a1x", "a1y", "a2", "a3", "b"]);
    }

    #[test]
    fn clear_children_reuses_nodes() {
        let mut t = FlatTree::default();
        let root = t.extend(None, ["a", "b"]);
        t.set_expanded(root[0], true);
        let kids = t.extend(Some(root[0]), ["a1", "a2"]);
        t.extend(Some(kids[1]), ["a2x"]);
        let total = t.nodes.len();
        t.clear_children(root[0]);
        assert_eq!(shown(&t), ["a", "b"]);
        t.extend(Some(root[0]), ["n1", "n2", "n3"]);
        assert_eq!(shown(&t), ["a", "n1", "n2", "n3", "b"]);
        assert_eq!(t.nodes.len(), total);
    }
}
