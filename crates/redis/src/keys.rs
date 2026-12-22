//! Compact store of keys and the views (list, tree and filter) computed off the
//! interface.
//!
//! Keys are stored only once and sorted by bytes. That way all the ones that share a
//! prefix sit together and a tree branch is just a stretch of the sorted list: there's no need
//! to store the tree. Every change produces an immutable `Snapshot` that the interface shows as is.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use thunderdb_core::search::fold;

/// Keys per block. Full blocks are shared; only the half-full one is copied.
const BLOCK: usize = 4096;
/// With few results, filtering shows the branches expanded.
const AUTO_EXPAND: usize = 200;

/// Batch of keys: the bytes one after another and where each one ends.
#[derive(Clone, Debug, Default)]
pub struct Block {
    bytes: Vec<u8>,
    ends: Vec<usize>,
}

impl Block {
    pub fn push(&mut self, key: &[u8]) {
        self.bytes.extend_from_slice(key);
        self.ends.push(self.bytes.len());
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    pub fn get(&self, index: usize) -> &[u8] {
        let start = index.checked_sub(1).map_or(0, |i| self.ends[i]);
        &self.bytes[start..self.ends[index]]
    }

    pub fn iter(&self) -> impl Iterator<Item = &[u8]> {
        (0..self.len()).map(|i| self.get(i))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Store {
    full: Vec<Arc<Block>>,
    open: Block,
}

impl Store {
    fn push(&mut self, key: &[u8]) -> u32 {
        let id = self.len();
        self.open.push(key);
        if self.open.len() == BLOCK {
            self.full.push(Arc::new(std::mem::take(&mut self.open)));
        }
        // The scan stops long before reaching 2^32 keys.
        u32::try_from(id).unwrap_or(u32::MAX)
    }

    fn len(&self) -> usize {
        self.full.len() * BLOCK + self.open.len()
    }

    pub fn get(&self, id: u32) -> &[u8] {
        let id = id as usize;
        self.full
            .get(id / BLOCK)
            .map_or(&self.open, |b| b)
            .get(id % BLOCK)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewMode {
    List,
    #[default]
    Tree,
}

/// Tree row. `first` is a position in the list of keys being shown.
#[derive(Clone, Copy, Debug)]
struct TreeRow {
    first: u32,
    /// Keys it contains; 0 if the row is a key.
    count: u32,
    label_start: u32,
    label_end: u32,
    depth: u16,
    open: bool,
}

/// What identifies a row even if its position changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowRef {
    Key(u32),
    /// Full prefix, with the trailing separator.
    Branch(Box<[u8]>),
}

pub struct Row<'a> {
    pub label: &'a [u8],
    pub depth: usize,
    pub kind: RowKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Key(u32),
    Branch { count: usize, open: bool },
}

/// Immutable state of the explorer, ready to draw.
#[derive(Debug, Default)]
pub struct Snapshot {
    /// Scan it belongs to: ids from another one are not valid.
    pub generation: u64,
    pub version: u64,
    /// Keys found, not counting repeats.
    pub total: usize,
    /// Keys that pass the filter.
    pub matched: usize,
    pub mode: ViewMode,
    /// Changes with every new filter or mode: the view goes back to the top.
    pub layout: u64,
    /// Version on which `top` and `selected` were computed.
    pub base: u64,
    /// Previous and current row of the first visible one and of the selected one. The latter may
    /// have ended up inside a collapsed branch or outside the filter.
    pub top: Option<(usize, usize)>,
    pub selected: Option<(usize, Option<usize>)>,
    keys: Store,
    ids: Arc<Vec<u32>>,
    rows: Option<Vec<TreeRow>>,
    separator_len: usize,
}

impl Snapshot {
    pub fn len(&self) -> usize {
        self.rows.as_ref().map_or(self.ids.len(), Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn key(&self, id: u32) -> &[u8] {
        self.keys.get(id)
    }

    pub fn row(&self, index: usize) -> Option<Row<'_>> {
        let Some(rows) = &self.rows else {
            let id = *self.ids.get(index)?;
            return Some(Row {
                label: self.keys.get(id),
                depth: 0,
                kind: RowKind::Key(id),
            });
        };
        let row = rows.get(index)?;
        let id = *self.ids.get(row.first as usize)?;
        let label = &self.keys.get(id)[row.label_start as usize..row.label_end as usize];
        Some(Row {
            label,
            depth: row.depth.into(),
            kind: if row.count == 0 {
                RowKind::Key(id)
            } else {
                RowKind::Branch {
                    count: row.count as usize,
                    open: row.open,
                }
            },
        })
    }

    /// Full key of the row, or the prefix if it's a branch.
    pub fn full_name(&self, index: usize) -> Option<&[u8]> {
        let Some(rows) = &self.rows else {
            return Some(self.keys.get(*self.ids.get(index)?));
        };
        let row = rows.get(index)?;
        let key = self.keys.get(*self.ids.get(row.first as usize)?);
        Some(if row.count == 0 {
            key
        } else {
            &key[..row.label_end as usize + self.separator_len]
        })
    }

    /// Keys of a branch, or the key itself if the row isn't a branch.
    pub fn keys_in(&self, index: usize) -> impl ExactSizeIterator<Item = &[u8]> {
        let range = match &self.rows {
            Some(rows) => rows.get(index).map_or(0..0, |r| {
                let first = r.first as usize;
                first..first + r.count.max(1) as usize
            }),
            None => index..index + 1,
        };
        let ids = self.ids.get(range).unwrap_or_default();
        ids.iter().map(|id| self.keys.get(*id))
    }

    pub fn reference(&self, index: usize) -> Option<RowRef> {
        Some(match self.row(index)?.kind {
            RowKind::Key(id) => RowRef::Key(id),
            RowKind::Branch { .. } => RowRef::Branch(self.full_name(index)?.into()),
        })
    }

    /// Checks one specific row without allocating.
    pub fn is_at(&self, index: usize, target: &RowRef) -> bool {
        match (self.row(index).map(|r| r.kind), target) {
            (Some(RowKind::Key(id)), RowRef::Key(wanted)) => id == *wanted,
            (Some(RowKind::Branch { .. }), RowRef::Branch(prefix)) => {
                self.full_name(index) == Some(prefix)
            }
            _ => false,
        }
    }

    /// Walks all the rows: in the interface, only if there's no other way.
    pub fn find(&self, target: &RowRef) -> Option<usize> {
        let Some(rows) = &self.rows else {
            let RowRef::Key(id) = target else { return None };
            return self.ids.iter().position(|i| i == id);
        };
        match target {
            RowRef::Key(id) => rows
                .iter()
                .position(|r| r.count == 0 && self.ids[r.first as usize] == *id),
            RowRef::Branch(prefix) => rows.iter().position(|r| {
                r.count > 0
                    && r.label_end as usize + self.separator_len == prefix.len()
                    && self
                        .keys
                        .get(self.ids[r.first as usize])
                        .starts_with(prefix)
            }),
        }
    }
}

/// What the user is looking at. The interface updates it every frame and the logic reads it so
/// that the view doesn't jump when new keys arrive.
#[derive(Debug, Default)]
pub struct Viewpoint {
    version: AtomicU64,
    top: AtomicU64,
    selected: AtomicU64,
}

impl Viewpoint {
    const NONE: u64 = u64::MAX;

    pub fn set(&self, version: u64, top: usize, selected: Option<usize>) {
        self.version.store(version, Ordering::Relaxed);
        self.top.store(top as u64, Ordering::Relaxed);
        let selected = selected.map_or(Self::NONE, |s| s as u64);
        self.selected.store(selected, Ordering::Relaxed);
    }

    fn get(&self) -> (u64, usize, Option<usize>) {
        // The three values may come from different frames: whoever uses them checks the rows.
        let row = |v: u64| usize::try_from(v).unwrap_or(usize::MAX);
        let selected = self.selected.load(Ordering::Relaxed);
        (
            self.version.load(Ordering::Relaxed),
            row(self.top.load(Ordering::Relaxed)),
            (selected != Self::NONE).then(|| row(selected)),
        )
    }
}

#[derive(Default)]
struct Filter {
    text: String,
    pattern: Option<Pattern>,
    /// Score of each key plus one; 0 if it doesn't pass the filter.
    scores: Vec<u16>,
}

/// Index of a scan's keys.
pub struct Index {
    keys: Store,
    /// Ids sorted by key, without repeats.
    order: Arc<Vec<u32>>,
    pending: Vec<u32>,
    separator: Vec<u8>,
    mode: ViewMode,
    expanded: HashSet<Vec<u8>>,
    /// Branches collapsed by hand while the filter expands them by itself.
    collapsed: HashSet<Vec<u8>>,
    filter: Filter,
    generation: u64,
    layout: u64,
    last: Arc<Snapshot>,
    /// Kept so that the old views' memory is freed here and not in the interface.
    _previous: Arc<Snapshot>,
}

impl Index {
    pub fn new(separator: &str) -> Self {
        Self {
            keys: Store::default(),
            order: Arc::default(),
            pending: Vec::new(),
            separator: separator.as_bytes().to_vec(),
            mode: ViewMode::default(),
            expanded: HashSet::new(),
            collapsed: HashSet::new(),
            filter: Filter::default(),
            generation: 0,
            layout: 0,
            last: Arc::default(),
            _previous: Arc::default(),
        }
    }

    /// Starts a new scan. The mode, the filter and the expanded branches are kept.
    pub fn reset(&mut self, generation: u64) {
        self.keys = Store::default();
        self.order = Arc::default();
        self.pending.clear();
        self.filter.scores.clear();
        self.generation = generation;
    }

    pub fn add(&mut self, batch: &Block) {
        for key in batch.iter() {
            let id = self.keys.push(key);
            self.pending.push(id);
        }
    }

    /// Removes keys that no longer exist. If they show up again they are added as new.
    pub fn remove(&mut self, batch: &Block) {
        self.merge_pending();
        let find = |key| {
            self.order
                .binary_search_by(|id| self.keys.get(*id).cmp(key))
        };
        let mut gone: Vec<usize> = batch.iter().filter_map(|key| find(key).ok()).collect();
        if gone.is_empty() {
            return;
        }
        gone.sort_unstable();
        gone.dedup();
        let mut kept = Vec::with_capacity(self.order.len() - gone.len());
        let mut at = 0;
        for row in gone {
            kept.extend_from_slice(&self.order[at..row]);
            at = row + 1;
        }
        kept.extend_from_slice(&self.order[at..]);
        self.order = Arc::new(kept);
    }

    pub fn set_mode(&mut self, mode: ViewMode) {
        self.mode = mode;
        self.layout += 1;
    }

    pub fn set_filter(&mut self, text: String) {
        if text == self.filter.text {
            return;
        }
        let pattern = Pattern::parse(&fold(&text), CaseMatching::Ignore, Normalization::Smart);
        self.filter = Filter {
            pattern: (!pattern.atoms.is_empty()).then_some(pattern),
            text,
            scores: Vec::new(),
        };
        self.collapsed.clear();
        self.layout += 1;
    }

    pub fn toggle(&mut self, prefix: &[u8]) {
        let set = if self.auto_expand(self.last.matched) {
            &mut self.collapsed
        } else {
            &mut self.expanded
        };
        if !set.remove(prefix) {
            set.insert(prefix.to_vec());
        }
    }

    fn auto_expand(&self, matched: usize) -> bool {
        self.filter.pattern.is_some() && matched <= AUTO_EXPAND
    }

    /// Computes the current view. It may take a while: never in the interface.
    pub fn build(&mut self, viewpoint: &Viewpoint) -> Arc<Snapshot> {
        self.merge_pending();
        let ids = self.filtered();
        let matched = ids.len();
        let tree = self.mode == ViewMode::Tree && !self.separator.is_empty();
        let rows = tree.then(|| self.tree_rows(&ids));
        let mut next = Snapshot {
            generation: self.generation,
            version: self.last.version + 1,
            total: self.order.len(),
            matched,
            mode: self.mode,
            layout: self.layout,
            base: 0,
            top: None,
            selected: None,
            keys: self.keys.clone(),
            ids,
            rows,
            separator_len: self.separator.len(),
        };
        let (version, top, selected) = viewpoint.get();
        if version == self.last.version && next.generation == self.last.generation {
            let moved = |row: usize| Some((row, next.find(&self.last.reference(row)?)?));
            let same_layout = next.layout == self.last.layout;
            let (top, selected) = (
                // At the very top no row is followed: the first ones should be visible.
                (top > 0 && same_layout).then(|| moved(top)).flatten(),
                selected.map(|row| (row, moved(row).map(|(_, new)| new))),
            );
            next.base = version;
            next.top = top;
            next.selected = selected;
        }
        let next = Arc::new(next);
        self._previous = std::mem::replace(&mut self.last, Arc::clone(&next));
        next
    }

    /// Merges in the new keys. SCAN may return the same one several times: they're dropped here.
    fn merge_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let mut new = std::mem::take(&mut self.pending);
        let keys = &self.keys;
        new.sort_unstable_by(|a, b| keys.get(*a).cmp(keys.get(*b)).then(a.cmp(b)));
        new.dedup_by(|a, b| keys.get(*a) == keys.get(*b));
        let old = self.order.as_slice();
        let mut merged = Vec::with_capacity(old.len() + new.len());
        let mut at = 0;
        for id in new {
            let key = keys.get(id);
            let end = gallop(old, at, |o| keys.get(*o) < key);
            merged.extend_from_slice(&old[at..end]);
            at = end;
            if old.get(at).is_none_or(|o| keys.get(*o) != key) {
                merged.push(id);
            }
        }
        merged.extend_from_slice(&old[at..]);
        self.order = Arc::new(merged);
    }

    fn filtered(&mut self) -> Arc<Vec<u32>> {
        let Some(pattern) = &self.filter.pattern else {
            return Arc::clone(&self.order);
        };
        let from = self.filter.scores.len();
        let scores = score(&self.keys, from, pattern);
        self.filter.scores.extend(scores);
        let scores = &self.filter.scores;
        let mut ids: Vec<u32> = self
            .order
            .iter()
            .copied()
            .filter(|id| scores[*id as usize] > 0)
            .collect();
        if self.mode == ViewMode::List {
            // Best first; on a tie, alphabetical order (the sort is stable).
            ids.sort_by_key(|id| std::cmp::Reverse(scores[*id as usize]));
        }
        Arc::new(ids)
    }

    fn tree_rows(&self, ids: &[u32]) -> Vec<TreeRow> {
        let auto = self.auto_expand(ids.len());
        let mut rows = Vec::new();
        // Our own stack: the depth depends on the user's data.
        let mut stack = vec![self.level(ids, 0, ids.len(), 0, 0).into_iter()];
        while let Some(level) = stack.last_mut() {
            let Some(mut row) = level.next() else {
                stack.pop();
                continue;
            };
            if row.count > 0 {
                let first = row.first as usize;
                let prefix = row.label_end as usize + self.separator.len();
                let name = &self.keys.get(ids[first])[..prefix];
                row.open = if auto {
                    !self.collapsed.contains(name)
                } else {
                    self.expanded.contains(name)
                };
                if row.open {
                    let end = first + row.count as usize;
                    let depth = row.depth.saturating_add(1);
                    stack.push(self.level(ids, first, end, prefix, depth).into_iter());
                }
            }
            rows.push(row);
        }
        rows
    }

    /// Children of a prefix: branches first and then keys.
    fn level(
        &self,
        ids: &[u32],
        start: usize,
        end: usize,
        prefix: usize,
        depth: u16,
    ) -> Vec<TreeRow> {
        let small = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let (mut branches, mut leaves) = (Vec::new(), Vec::new());
        let mut at = start;
        while at < end {
            let key = self.keys.get(ids[at]);
            let mut row = TreeRow {
                first: small(at),
                count: 0,
                label_start: small(prefix),
                label_end: small(key.len()),
                depth,
                open: false,
            };
            match find(&key[prefix..], &self.separator) {
                Some(found) => {
                    let branch = &key[..prefix + found + self.separator.len()];
                    let next = gallop(&ids[..end], at, |id| self.keys.get(*id).starts_with(branch));
                    row.count = small(next - at);
                    row.label_end = small(prefix + found);
                    branches.push(row);
                    at = next;
                }
                None => {
                    leaves.push(row);
                    at += 1;
                }
            }
        }
        // In the sorted list the separator counts as one more letter and `115:` comes before `11:`.
        let label = |r: &TreeRow| {
            let key = self.keys.get(ids[r.first as usize]);
            &key[prefix..r.label_end as usize]
        };
        branches.sort_by(|a, b| label(a).cmp(label(b)));
        branches.append(&mut leaves);
        branches
    }
}

fn find(text: &[u8], wanted: &[u8]) -> Option<usize> {
    match wanted {
        [byte] => text.iter().position(|b| b == byte),
        _ => text.windows(wanted.len()).position(|w| w == wanted),
    }
}

/// First position from `from` that doesn't meet the condition. It advances in doubling jumps, so
/// the cost depends on how far it is and not on the size of the list.
fn gallop<T>(items: &[T], from: usize, holds: impl Fn(&T) -> bool) -> usize {
    let (mut low, mut step) = (from, 1);
    while let Some(item) = items.get(low + step - 1) {
        if !holds(item) {
            break;
        }
        low += step;
        step *= 2;
    }
    let high = (low + step - 1).min(items.len());
    low + items[low..high].partition_point(holds)
}

/// Scores the keys from `from`, spread across the available cores.
fn score(keys: &Store, from: usize, pattern: &Pattern) -> Vec<u16> {
    const CHUNK: usize = 20_000;
    let total = keys.len();
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let chunk = (total - from).div_ceil(cores).max(CHUNK);
    let run = |start: usize| {
        let mut matcher = Matcher::new(Config::DEFAULT);
        let mut buffer = Vec::new();
        (start..(start + chunk).min(total))
            .map(|id| {
                let key = keys.get(u32::try_from(id).unwrap_or(u32::MAX));
                let text = String::from_utf8_lossy(key);
                let score = pattern.score(Utf32Str::new(&text, &mut buffer), &mut matcher);
                score.map_or(0, |s| u16::try_from(s + 1).unwrap_or(u16::MAX))
            })
            .collect::<Vec<u16>>()
    };
    let starts: Vec<usize> = (from..total).step_by(chunk).collect();
    if starts.len() < 2 {
        return starts.into_iter().flat_map(run).collect();
    }
    std::thread::scope(|scope| {
        let workers: Vec<_> = starts
            .into_iter()
            .map(|start| scope.spawn(move || run(start)))
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    })
}

/// Key for display: bytes that aren't UTF-8 show as `\xNN`.
pub fn display(key: &[u8]) -> Cow<'_, str> {
    if let Ok(text) = std::str::from_utf8(key) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(key.len() + 16);
    for chunk in key.utf8_chunks() {
        out.push_str(chunk.valid());
        for byte in chunk.invalid() {
            let _ = write!(out, "\\x{byte:02x}");
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(keys: &[&str]) -> Index {
        let mut index = Index::new(":");
        add(&mut index, keys);
        index
    }

    fn add(index: &mut Index, keys: &[&str]) {
        let mut block = Block::default();
        for key in keys {
            block.push(key.as_bytes());
        }
        index.add(&block);
    }

    /// Rows as text: indentation, label and count of the branches.
    fn shown(s: &Snapshot) -> Vec<String> {
        (0..s.len())
            .map(|i| {
                let row = s.row(i).unwrap();
                let label = format!("{}{}", " ".repeat(row.depth), display(row.label));
                match row.kind {
                    RowKind::Key(_) => label,
                    RowKind::Branch { count, .. } => format!("{label}/{count}"),
                }
            })
            .collect()
    }

    fn build(index: &mut Index) -> Arc<Snapshot> {
        index.build(&Viewpoint::default())
    }

    #[test]
    fn sorts_and_drops_repeated_keys() {
        let mut i = index(&["b", "a", "b"]);
        i.set_mode(ViewMode::List);
        assert_eq!(shown(&build(&mut i)), ["a", "b"]);
        add(&mut i, &["c", "a", "0", "bb", "c"]);
        let s = build(&mut i);
        assert_eq!(shown(&s), ["0", "a", "b", "bb", "c"]);
        assert_eq!(s.total, 5);
    }

    #[test]
    fn tree_groups_by_prefix() {
        let mut i = index(&["u:2:x", "u:1", "u", "v:", "u:2:y", "u-z", "::a"]);
        assert_eq!(shown(&build(&mut i)), ["/1", "u/3", "v/1", "u", "u-z"]);
        i.toggle(b"u:");
        i.toggle(b"u:2:");
        i.toggle(b"v:");
        i.toggle(b":");
        i.toggle(b"::");
        let s = build(&mut i);
        assert_eq!(
            shown(&s),
            [
                "/1", " /1", "  a", "u/3", " 2/2", "  x", "  y", " 1", "v/1", " ", "u", "u-z"
            ]
        );
        assert_eq!(s.full_name(4), Some(&b"u:2:"[..]));
        assert_eq!(s.full_name(5), Some(&b"u:2:x"[..]));
        i.toggle(b"u:");
        assert_eq!(shown(&build(&mut i)).len(), 8);
    }

    #[test]
    fn removed_keys_disappear_and_can_come_back() {
        let mut i = index(&["a:1", "a:2", "a:3", "b"]);
        let s = build(&mut i);
        let branch: Vec<_> = s.keys_in(0).collect();
        assert_eq!(branch, [b"a:1", b"a:2", b"a:3"]);
        let mut gone = Block::default();
        for key in ["a:3", "a:1", "nada", "a:1"] {
            gone.push(key.as_bytes());
        }
        i.remove(&gone);
        assert_eq!(shown(&build(&mut i)), ["a/1", "b"]);
        add(&mut i, &["a:1"]);
        assert_eq!(shown(&build(&mut i)), ["a/2", "b"]);
    }

    #[test]
    fn branches_are_sorted_by_name() {
        let mut i = index(&["11:a", "115:a", "1:a", "11"]);
        assert_eq!(shown(&build(&mut i)), ["1/1", "11/1", "115/1", "11"]);
    }

    #[test]
    fn long_separators_and_no_separator() {
        let mut i = Index::new("::");
        add(&mut i, &["a::b", "a:c", "a::d"]);
        assert_eq!(shown(&build(&mut i)), ["a/2", "a:c"]);
        let mut i = Index::new("");
        add(&mut i, &["a:b"]);
        assert_eq!(shown(&build(&mut i)), ["a:b"]);
    }

    #[test]
    fn the_filter_ignores_capitals_and_accents() {
        let mut i = Index::new(":");
        add(&mut i, &["Logística:1", "logistica:2", "other"]);
        for text in ["logistica", "LOGÍSTICA", "Logistica"] {
            i.set_filter(text.into());
            assert_eq!(build(&mut i).matched, 2, "{text}");
        }
    }

    #[test]
    fn filter_opens_the_branches_it_finds() {
        let mut i = index(&["usuario:1:nombre", "usuario:2:edad", "cola:nombre"]);
        i.set_filter("nombre".into());
        let s = build(&mut i);
        assert_eq!((s.matched, s.total), (2, 3));
        assert_eq!(shown(&s).len(), 5);
        i.toggle(b"usuario:");
        assert_eq!(shown(&build(&mut i)).len(), 3);
        // Keys that arrive later are filtered too.
        add(&mut i, &["x:nombre", "x:otro"]);
        assert_eq!(build(&mut i).matched, 3);
        i.set_filter(String::new());
        assert_eq!(shown(&build(&mut i)), ["cola/1", "usuario/2", "x/2"]);
    }

    #[test]
    fn best_matches_go_first_in_the_list() {
        let mut i = index(&["a:m-e-n-u", "z:menu"]);
        i.set_mode(ViewMode::List);
        i.set_filter("menu".into());
        assert_eq!(shown(&build(&mut i)), ["z:menu", "a:m-e-n-u"]);
    }

    #[test]
    fn the_view_follows_its_rows_when_keys_arrive() {
        let mut i = index(&["d", "e", "f", "g:1"]);
        let first = build(&mut i);
        let view = Viewpoint::default();
        view.set(first.version, 2, Some(0));
        add(&mut i, &["a", "b:1", "e"]);
        let s = i.build(&view);
        assert_eq!(shown(&s), ["b/1", "g/1", "a", "d", "e", "f"]);
        assert_eq!(
            (s.base, s.top, s.selected),
            (first.version, Some((2, 4)), Some((0, Some(1))))
        );
        assert!(s.is_at(1, &RowRef::Branch(b"g:"[..].into())));
        // A view that is no longer the latest is no use as a reference.
        let later = i.build(&view);
        assert_eq!((later.top, later.selected), (None, None));
    }

    #[test]
    fn many_keys_across_blocks() {
        let keys: Vec<String> = (0..50_000).map(|n| format!("k:{}:{n}", n % 7)).collect();
        let mut i = Index::new(":");
        for chunk in keys.chunks(977) {
            let refs: Vec<&str> = chunk.iter().map(String::as_str).collect();
            add(&mut i, &refs);
            if chunk[0].ends_with('5') {
                build(&mut i);
            }
        }
        i.toggle(b"k:");
        let s = build(&mut i);
        assert_eq!((s.total, s.len()), (50_000, 8));
        i.set_mode(ViewMode::List);
        i.set_filter("49999".into());
        let s = build(&mut i);
        assert_eq!(shown(&s)[0], "k:5:49999");
        let mut sorted = keys.clone();
        sorted.sort();
        i.set_filter(String::new());
        assert_eq!(shown(&build(&mut i)), sorted);
    }

    #[test]
    fn shows_invalid_utf8() {
        assert_eq!(display(b"a\xff\xc3\xb1"), "a\\xffñ");
    }
}
