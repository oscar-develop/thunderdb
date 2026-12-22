//! Key explorer: pattern, filter, list or tree, type and expiry.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    Align, Button, Color32, Frame, Id, Key, Label, Layout, Margin, Panel, RichText, Spinner,
    TextEdit, Ui,
};
use thunderdb_core::UiError;
use thunderdb_core::link::UiLink;
use thunderdb_redis::explorer::{KeyType, Meta, MetaReply, ScanState, ScanStatus, Ttl};
use thunderdb_redis::keys::{RowKind, RowRef, Snapshot, ViewMode, Viewpoint, display};
use thunderdb_redis::ops::DeleteStatus;
use thunderdb_redis::session::{RedisCmd, RedisEvt};

use super::detail::DetailView;
use super::key_filter::{Action, KeyFilterBar};
use crate::i18n::{self, count, number, tr};
use crate::theme::{Palette, palette};
use crate::widgets::confirm::Confirm;
use crate::widgets::controls;
use crate::widgets::icons;
use crate::widgets::list::ListState;
use crate::widgets::tree_view::{TreeEvent, TreeRow, TreeSource, tree_view};
use crate::widgets::wrap;

/// Wait before asking for types again after a failure.
const RETRY: Duration = Duration::from_secs(5);

pub type Link = UiLink<RedisCmd, RedisEvt>;

pub struct KeysView {
    viewpoint: Arc<Viewpoint>,
    snapshot: Arc<Snapshot>,
    list: ListState,
    /// The selection is a key or a branch, not a row number: rows move.
    selected: Option<RowRef>,
    pattern: String,
    /// The name, type and expiry chosen without writing the pattern.
    bar: KeyFilterBar,
    filter: String,
    generation: u64,
    status: ScanStatus,
    metas: HashMap<u32, Meta>,
    /// A type query is on its way. Only one is launched at a time: when scrolling fast, the ones
    /// where it stops are asked for, not the ones along the whole way.
    asking: bool,
    meta_error: Option<(UiError, Instant)>,
    read_only: bool,
    pub detail: DetailView,
    /// Branch to delete, waiting for confirmation.
    confirm: Option<(Confirm, Arc<Snapshot>, usize)>,
    deleting: Option<DeleteStatus>,
}

impl KeysView {
    pub fn new(viewpoint: Arc<Viewpoint>, read_only: bool) -> Self {
        Self {
            read_only,
            detail: DetailView::new(read_only),
            confirm: None,
            deleting: None,
            viewpoint,
            snapshot: Arc::default(),
            list: ListState::default(),
            selected: None,
            pattern: String::new(),
            bar: KeyFilterBar::default(),
            filter: String::new(),
            generation: 0,
            status: ScanStatus::default(),
            metas: HashMap::new(),
            asking: false,
            meta_error: None,
        }
    }

    pub fn scan(&mut self, link: &Link) {
        if self.bar.visual {
            self.pattern = self.bar.filter.pattern();
        }
        self.generation += 1;
        self.status = ScanStatus {
            generation: self.generation,
            ..ScanStatus::default()
        };
        self.meta_error = None;
        link.send(RedisCmd::Scan {
            generation: self.generation,
            pattern: self.pattern.trim().to_owned(),
            narrowing: self.bar.narrowing(),
        });
    }

    pub fn status_changed(&mut self, status: ScanStatus) {
        if status.generation == self.generation {
            self.status = status;
        }
    }

    pub fn metas_arrived(&mut self, reply: MetaReply) {
        self.asking = false;
        match reply.result {
            Ok(metas) => {
                self.meta_error = None;
                if reply.generation == self.snapshot.generation {
                    self.metas.extend(metas);
                }
            }
            Err(e) => self.meta_error = Some((e, Instant::now() + RETRY)),
        }
    }

    /// Switches to a new view without moving what is being looked at.
    pub fn keys_arrived(&mut self, next: Arc<Snapshot>) {
        let same_scan = next.generation == self.snapshot.generation;
        let same_layout = next.layout == self.snapshot.layout;
        let mapped = next.base == self.snapshot.version && same_scan;
        if !same_scan {
            self.metas.clear();
            // Key ids belong to another scan; prefixes are still valid.
            self.selected = self
                .selected
                .take()
                .filter(|s| matches!(s, RowRef::Branch(_)));
        }
        if !same_layout {
            self.list.scroll.set_top(0.0);
        } else if mapped && let Some((old, new)) = next.top {
            let top = self.list.scroll.top();
            self.list.scroll.set_top(top - old as f64 + new as f64);
        }
        self.list.selected = self.selected.as_ref().and_then(|wanted| {
            let new = match next.selected {
                Some((old, new)) if mapped && self.list.selected == Some(old) => {
                    // If it's no longer visible there's nothing to look for.
                    new?.into()
                }
                _ => None,
            };
            [new, self.list.selected]
                .into_iter()
                .flatten()
                .find(|row| next.is_at(*row, wanted))
                .or_else(|| next.find(wanted))
        });
        if !same_layout && let Some(row) = self.list.selected {
            self.list.scroll.reveal(row);
        }
        self.snapshot = next;
    }

    pub fn ui(&mut self, ui: &mut Ui, link: &Link) {
        let margin = Margin::symmetric(10, 6);
        Panel::top("redis-keys-search")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| self.search(ui, link));
        if self.detail.is_open() {
            let width = ui.available_width();
            Panel::right("redis-detail")
                .resizable(true)
                .default_size(width * 0.55)
                .size_range(280.0..=(width - 220.0).max(280.0))
                .frame(Frame::new())
                .show(ui, |ui| {
                    // Without this the panel would shrink to the size of its content.
                    ui.set_min_size(ui.available_size());
                    self.detail.ui(ui, link);
                });
        }
        Panel::bottom("redis-keys-status")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| self.footer(ui, link));
        if self.snapshot.is_empty() {
            self.empty(ui);
            return;
        }
        let rows = self.list(ui, link);
        self.ask_metas(ui, link, rows);
    }

    /// Dialogs: drawn even if the list is empty.
    pub fn dialogs(&mut self, ui: &Ui, link: &Link) {
        self.detail.dialogs(ui, link);
        if let Some(key) = self.detail.touched.take() {
            self.forget_meta(&key);
        }
        if let Some(confirm) = &mut self.bar.leave
            && let Some(accepted) = confirm.show(ui.ctx())
        {
            self.bar.leave = None;
            if accepted {
                self.bar.visual = true;
                self.scan(link);
            }
        }
        if let Some((confirm, ..)) = &mut self.confirm
            && let Some(accepted) = confirm.show(ui.ctx())
            && let Some((_, snapshot, row)) = self.confirm.take()
            && accepted
        {
            self.deleting = Some(DeleteStatus {
                total: snapshot.keys_in(row).len(),
                ..DeleteStatus::default()
            });
            link.send(RedisCmd::DeleteBranch { snapshot, row });
        }
    }

    pub fn delete_progress(&mut self, status: DeleteStatus) {
        // If it went well there's no need to say anything: the keys are gone.
        let done = status.end.as_ref().is_some_and(Result::is_ok);
        self.deleting = (!done).then_some(status);
    }

    fn forget_meta(&mut self, key: &[u8]) {
        let known = self.metas.keys().copied();
        let mut known = known.filter(|id| self.snapshot.key(*id) == key);
        if let Some(id) = known.next() {
            self.metas.remove(&id);
        }
    }

    fn ask_delete_branch(&mut self, row: usize) {
        let Some(prefix) = self.snapshot.full_name(row) else {
            return;
        };
        let prefix = display(prefix).into_owned();
        let amount = self.snapshot.keys_in(row).len();
        let title = format!(
            "{} {}",
            tr(i18n::DELETE),
            count(amount, i18n::KEY, i18n::KEYS)
        );
        let confirm = Confirm::new(title, tr(i18n::DELETE_BRANCH_HELP), tr(i18n::DELETE))
            .code(format!("{prefix}*"))
            .type_to_confirm(prefix);
        self.confirm = Some((confirm, Arc::clone(&self.snapshot), row));
    }

    fn search(&mut self, ui: &mut Ui, link: &Link) {
        let mut action = None;
        ui.horizontal(|ui| {
            // List and Tree go first, on the right, so the rest takes what is left and wraps in
            // whole pieces instead of running under them.
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut mode = self.snapshot.mode;
                let modes = [
                    (ViewMode::Tree, tr(i18n::VIEW_TREE)),
                    (ViewMode::List, tr(i18n::VIEW_LIST)),
                ];
                if controls::segmented(ui, "redis-mode", &mut mode, &modes) {
                    link.send(RedisCmd::SetMode(mode));
                }
                wrap::row(ui, |ui| {
                    let enter = wrap::together(ui, "name", |ui| {
                        if self.bar.visual {
                            self.bar.name(ui)
                        } else {
                            let pattern = ui
                                .add(
                                    TextEdit::singleline(&mut self.pattern)
                                        .hint_text(tr(i18n::KEY_PATTERN))
                                        .desired_width(230.0),
                                )
                                .on_hover_text(tr(i18n::KEY_PATTERN_HELP));
                            pattern.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                        }
                    });
                    ui.separator();
                    action = wrap::together(ui, "narrowing", |ui| self.bar.narrowing_ui(ui));
                    if ui.button(tr(i18n::SEARCH)).clicked() || enter {
                        action = Some(Action::Search);
                    }
                    action = action.or(self.bar.switch_link(ui));
                });
            });
        });
        match action {
            Some(Action::Search) => self.scan(link),
            Some(Action::ToPattern) => {
                self.pattern = self.bar.filter.pattern();
                self.bar.visual = false;
            }
            Some(Action::ToVisual) if !self.bar.take_pattern(&self.pattern) => {
                self.bar.leave = Some(Confirm::new(
                    tr(i18n::LEAVE_SQL_TITLE),
                    tr(i18n::LEAVE_PATTERN_BODY),
                    tr(i18n::LEAVE_SQL),
                ));
            }
            Some(Action::ToVisual) => {}
            None => {}
        }
        ui.horizontal(|ui| {
            if !self.read_only
                && controls::icon_text_button(ui, &icons::PLUS, tr(i18n::NEW_KEY), false).clicked()
            {
                self.detail.create();
            }
            if !self.read_only {
                ui.separator();
            }
            let hint = tr(i18n::KEY_FILTER);
            let filter = controls::search_field(ui, &mut self.filter, hint, 250.0)
                .on_hover_text(tr(i18n::KEY_FILTER_HELP));
            if filter.changed() {
                link.send(RedisCmd::SetFilter(self.filter.clone()));
            }
        });
    }

    fn footer(&mut self, ui: &mut Ui, link: &Link) {
        let p = palette(ui);
        if let Some(status) = &self.deleting {
            let mut close = false;
            ui.horizontal(|ui| match &status.end {
                Some(Err(e)) => {
                    close = ui.button(tr(i18n::CLOSE)).clicked();
                    let text = format!("{}: {}", tr(e.title), e.detail);
                    ui.add(Label::new(RichText::new(text).color(p.error)).truncate());
                }
                _ => {
                    ui.add(Spinner::new().size(14.0));
                    let (visited, total) = (number(status.visited), number(status.total));
                    ui.label(format!("{} {visited} / {total}", tr(i18n::DELETING)));
                    if ui.button(tr(i18n::STOP)).clicked() {
                        link.send(RedisCmd::StopDelete);
                    }
                }
            });
            if close {
                self.deleting = None;
            }
        }
        ui.horizontal(|ui| {
            let s = &self.snapshot;
            let mut count = count(s.total, i18n::KEY, i18n::KEYS);
            if s.matched != s.total {
                count = format!("{} / {count}", number(s.matched));
            }
            ui.label(count);
            if self.status.state != ScanState::Done
                && let Some(size) = self.status.database_size.filter(|s| *s > 0)
            {
                ui.weak(format!("{} %", self.status.visited * 100 / size));
            }
            match &self.status.state {
                ScanState::Running => {
                    ui.add(Spinner::new().size(14.0));
                }
                ScanState::Limit => {
                    ui.label(RichText::new(tr(i18n::SCAN_LIMIT)).color(p.accent_ink));
                }
                ScanState::Stopped => {
                    ui.label(RichText::new(tr(i18n::SCAN_STOPPED)).color(p.accent_ink));
                }
                ScanState::Failed(e) => {
                    let text = format!("{}: {}", tr(e.title), e.detail);
                    ui.add(Label::new(RichText::new(text).color(p.error)).truncate());
                }
                ScanState::Done => {}
            }
            if let Some((e, _)) = &self.meta_error {
                let text = format!("{}: {}", tr(e.title), e.detail);
                ui.add(Label::new(RichText::new(text).color(p.error)).truncate());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.status.state == ScanState::Running {
                    if ui.button(tr(i18n::STOP)).clicked() {
                        link.send(RedisCmd::StopScan);
                    }
                    return;
                }
                if ui.button(tr(i18n::RELOAD)).clicked() {
                    self.scan(link);
                }
                let paused = self.status.state != ScanState::Done;
                if paused && ui.add(Button::new(tr(i18n::CONTINUE))).clicked() {
                    link.send(RedisCmd::ResumeScan);
                }
            });
        });
    }

    fn empty(&self, ui: &mut Ui) {
        let narrowed = self.bar.narrowing() != Default::default();
        let text = if self.snapshot.total > 0 {
            i18n::NO_FILTER_RESULTS
        } else if matches!(self.status.state, ScanState::Running) {
            i18n::SEARCHING
        } else if narrowed || (self.bar.visual && !self.pattern.is_empty()) {
            i18n::NO_MATCHING_KEYS
        } else if thunderdb_redis::explorer::is_glob(self.pattern.trim()) {
            i18n::NO_KEYS
        } else {
            i18n::NO_EXACT_KEY
        };
        ui.centered_and_justified(|ui| ui.weak(tr(text)));
    }

    fn list(&mut self, ui: &mut Ui, link: &Link) -> Range<usize> {
        let source = Rows {
            snapshot: &self.snapshot,
            metas: &self.metas,
            now: Instant::now(),
            palette: palette(ui),
        };
        let id = Id::unique(("redis-keys", ui.scope_id()));
        let out = tree_view(ui, id, &mut self.list, &source);
        let snapshot = Arc::clone(&self.snapshot);
        let snapshot = &*snapshot;
        let mut open = None;
        match out.event {
            Some(TreeEvent::Toggle(row)) => {
                if let Some(prefix) = snapshot.full_name(row) {
                    link.send(RedisCmd::Toggle(prefix.into()));
                }
            }
            Some(TreeEvent::Copy(row)) => copy(ui, snapshot, row),
            Some(TreeEvent::Open(row)) => open = Some(row),
            Some(TreeEvent::Action(_)) | None => {}
        }
        let selected = self.list.selected;
        let mut delete = None;
        controls::context_menu(&out.response, |ui| {
            if ui.button(tr(i18n::COPY_KEY)).clicked() {
                if let Some(row) = selected {
                    copy(ui, snapshot, row);
                }
                ui.close();
            }
            if !self.read_only && ui.button(tr(i18n::DELETE)).clicked() {
                delete = selected;
                ui.close();
            }
        });
        if let Some(row) = delete {
            match snapshot.row(row).map(|r| r.kind) {
                Some(RowKind::Key(id)) => self.detail.ask_delete(snapshot.key(id).into()),
                Some(RowKind::Branch { .. }) => self.ask_delete_branch(row),
                None => {}
            }
        }
        if out.response.clicked() {
            open = open.or(selected);
        }
        if let Some(row) = selected {
            let known = self.selected.as_ref();
            if !known.is_some_and(|known| snapshot.is_at(row, known)) {
                self.selected = snapshot.reference(row);
                // With the arrows, what is walked through gets expanded too.
                open = open.or(Some(row));
            }
        }
        if let Some(row) = open
            && let Some(RowKind::Key(id)) = snapshot.row(row).map(|r| r.kind)
        {
            self.detail.open(link, snapshot.key(id).into());
        }
        self.viewpoint
            .set(snapshot.version, self.list.scroll.top() as usize, selected);
        out.rows
    }

    /// Asks for the type and expiry of the visible rows that aren't known yet.
    fn ask_metas(&mut self, ui: &Ui, link: &Link, rows: Range<usize>) {
        let now = Instant::now();
        let mut expiring = false;
        let mut missing = Vec::new();
        for row in rows {
            let Some(RowKind::Key(id)) = self.snapshot.row(row).map(|r| r.kind) else {
                continue;
            };
            let known = match self.metas.get(&id) {
                Some(Meta::Found(_, Ttl::Expires(at))) => {
                    expiring = true;
                    // On expiring it's asked again: it may have been renewed.
                    *at > now
                }
                Some(_) => true,
                None => false,
            };
            if !known {
                missing.push((id, self.snapshot.key(id).into()));
            }
        }
        if expiring {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        if let Some((_, retry)) = &self.meta_error
            && *retry > now
        {
            ui.ctx().request_repaint_after(*retry - now);
            return;
        }
        if !missing.is_empty() && !self.asking {
            self.asking = true;
            link.send(RedisCmd::Inspect {
                generation: self.snapshot.generation,
                keys: missing,
            });
        }
    }
}

fn copy(ui: &Ui, snapshot: &Snapshot, row: usize) {
    if let Some(name) = snapshot.full_name(row) {
        ui.ctx().copy_text(display(name).into_owned());
    }
}

struct Rows<'a> {
    snapshot: &'a Snapshot,
    metas: &'a HashMap<u32, Meta>,
    now: Instant,
    palette: &'a Palette,
}

impl TreeSource for Rows<'_> {
    fn len(&self) -> usize {
        self.snapshot.len()
    }

    fn row(&self, index: usize) -> Option<TreeRow<'_>> {
        let row = self.snapshot.row(index)?;
        let label = if row.label.is_empty() {
            tr(i18n::EMPTY_NAME).into()
        } else {
            display(row.label)
        };
        let (detail, tag, open) = match row.kind {
            RowKind::Branch { count, open } => (number(count).into(), None, Some(open)),
            RowKind::Key(id) => {
                let (tag, color, detail) = self.describe(id);
                (detail.into(), Some((tag.into(), color)), None)
            }
        };
        Some(TreeRow {
            label,
            detail,
            tag,
            depth: row.depth,
            open,
        })
    }
}

impl Rows<'_> {
    fn describe(&self, id: u32) -> (&str, Color32, String) {
        let p = self.palette;
        match self.metas.get(&id) {
            None => ("…", p.muted, String::new()),
            Some(Meta::Gone) => ("—", p.muted, tr(i18n::KEY_GONE).into()),
            Some(Meta::Denied) => ("?", p.muted, tr(i18n::KEY_DENIED).into()),
            Some(Meta::Found(kind, ttl)) => {
                let (name, color) = describe_type(kind, p);
                let ttl = match ttl {
                    Ttl::Forever => String::new(),
                    Ttl::Expires(at) => remaining(at.saturating_duration_since(self.now).as_secs()),
                };
                (name, color, ttl)
            }
        }
    }
}

pub fn describe_type<'a>(kind: &'a KeyType, p: &Palette) -> (&'a str, Color32) {
    match kind {
        KeyType::String => ("string", p.string),
        KeyType::Hash => ("hash", p.key),
        KeyType::List => ("list", p.number),
        KeyType::Set => ("set", p.ok),
        KeyType::SortedSet => ("zset", p.accent_ink),
        KeyType::Stream => ("stream", p.error),
        KeyType::Other(name) => (name, p.ink),
    }
}

/// The two largest units: `3 d 4 h`, `12 min 5 s`.
pub fn remaining(seconds: u64) -> String {
    let (days, hours) = (seconds / 86_400, seconds / 3600 % 24);
    let (minutes, secs) = (seconds / 60 % 60, seconds % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{secs} s"),
        (0, 0, m) => format!("{m} min {secs} s"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::accesskit::Role;
    use eframe::egui::{Pos2, vec2};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use thunderdb_core::link::link;
    use thunderdb_redis::keys::{Block, Index};
    use thunderdb_redis::session::RedisEvt;

    type State = (KeysView, Link);

    fn harness(view: KeysView) -> Harness<'static, State> {
        let (link, worker) = link(8, Arc::new(|| {}));
        // With nobody on the other end, commands stay in the queue.
        std::mem::forget(worker);
        Harness::builder()
            .with_size(vec2(1000.0, 800.0))
            .build_ui_state(
                |ui, (view, link): &mut State| {
                    crate::theme::install(ui.ctx());
                    view.ui(ui, link)
                },
                (view, link),
            )
    }

    fn block(keys: impl IntoIterator<Item = String>) -> Block {
        let mut block = Block::default();
        for key in keys {
            block.push(key.as_bytes());
        }
        block
    }

    #[test]
    fn selection_and_view_stay_put_while_keys_arrive() {
        let viewpoint = Arc::new(Viewpoint::default());
        let mut index = Index::new(":");
        index.set_mode(ViewMode::List);
        index.add(&block((500..1000).map(|n| format!("k{n}"))));
        let mut view = KeysView::new(Arc::clone(&viewpoint), false);
        view.keys_arrived(index.build(&viewpoint));
        let mut h = harness(view);
        h.run_steps(2);
        h.state_mut().0.list.scroll.set_top(100.0);
        h.run_steps(2);
        let at = Pos2::new(300.0, 300.0);
        h.hover_at(at);
        h.drag_at(at);
        h.drop_at(at);
        h.run_steps(2);
        let name = |h: &Harness<'_, State>| {
            let view = &h.state().0;
            let row = view.list.selected.unwrap();
            display(view.snapshot.full_name(row).unwrap()).into_owned()
        };
        let before = (name(&h), h.state().0.list.scroll.top());
        assert!(before.0.as_str() > "k600", "{before:?}");

        // 500 keys arrive above it: the row is different, but the key and its place don't change.
        index.add(&block((0..500).map(|n| format!("k{n:03}"))));
        h.state_mut().0.keys_arrived(index.build(&viewpoint));
        h.run_steps(2);
        assert_eq!((name(&h), h.state().0.list.scroll.top() - 500.0), before);

        // When filtering it stops being visible; when the filter is removed it's selected again.
        index.set_filter("k001".into());
        h.state_mut().0.keys_arrived(index.build(&viewpoint));
        h.run_steps(2);
        assert_eq!(h.state().0.list.selected, None);
        index.set_filter(String::new());
        h.state_mut().0.keys_arrived(index.build(&viewpoint));
        h.run_steps(2);
        assert_eq!(name(&h), before.0);
    }

    #[test]
    fn a_branch_is_deleted_only_after_typing_its_name() {
        let viewpoint = Arc::new(Viewpoint::default());
        let mut index = Index::new(":");
        index.add(&block((0..20).map(|n| format!("temp:{n}"))));
        let mut view = KeysView::new(Arc::clone(&viewpoint), false);
        view.keys_arrived(index.build(&viewpoint));
        let (link, mut worker) = link::<RedisCmd, RedisEvt>(8, Arc::new(|| {}));
        let mut h = Harness::builder()
            .with_size(vec2(1000.0, 800.0))
            .build_ui_state(
                |ui, (view, link): &mut State| {
                    crate::theme::install(ui.ctx());
                    view.ui(ui, link);
                    view.dialogs(ui, link);
                },
                (view, link),
            );
        h.run_steps(2);
        // The first row, just below the search rows, which end with "New key".
        let below = h.get_by_label(tr(i18n::NEW_KEY)).rect().bottom();
        let at = Pos2::new(300.0, below + 20.0);
        h.hover_at(at);
        for pressed in [true, false] {
            h.event(eframe::egui::Event::PointerButton {
                pos: at,
                button: eframe::egui::PointerButton::Secondary,
                pressed,
                modifiers: eframe::egui::Modifiers::NONE,
            });
        }
        h.run_steps(3);
        h.get_by_label(tr(i18n::DELETE)).click();
        h.run_steps(3);
        // Without typing the name, the button does nothing.
        h.get_by_label(tr(i18n::DELETE)).click();
        h.run_steps(2);
        assert!(h.state().0.deleting.is_none() && h.state().0.confirm.is_some());
        let inputs = h.get_all_by_role(eframe::egui::accesskit::Role::TextInput);
        inputs.last().unwrap().focus();
        h.run_steps(2);
        h.event(eframe::egui::Event::Text("temp:".into()));
        h.run_steps(2);
        h.get_by_label(tr(i18n::DELETE)).click();
        h.run_steps(2);
        assert_eq!(h.state().0.deleting.as_ref().unwrap().total, 20);
        drop(h);
        let deletes = std::iter::from_fn(|| worker.blocking_recv())
            .filter(|r| matches!(r.cmd, RedisCmd::DeleteBranch { .. }));
        assert_eq!(deletes.count(), 1);
    }

    /// The scans sent so far: pattern and narrowing.
    fn scans(
        worker: &mut thunderdb_core::link::WorkerLink<RedisCmd, RedisEvt>,
    ) -> Vec<(String, thunderdb_redis::filter::Narrowing)> {
        std::iter::from_fn(|| worker.try_recv())
            .filter_map(|r| match r.cmd {
                RedisCmd::Scan {
                    pattern, narrowing, ..
                } => Some((pattern, narrowing)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_key_filter_searches_by_name_type_and_expiry() {
        use super::super::key_filter::ExpiryChoice;
        use thunderdb_redis::filter::{Expiry, Kind, NameOp, Narrowing};
        let view = KeysView::new(Arc::new(Viewpoint::default()), false);
        let (link, mut worker) = link::<RedisCmd, RedisEvt>(32, Arc::new(|| {}));
        let mut h = Harness::builder()
            .with_size(vec2(1300.0, 800.0))
            .build_ui_state(
                |ui, (view, link): &mut State| {
                    crate::theme::install(ui.ctx());
                    view.ui(ui, link);
                    view.dialogs(ui, link);
                },
                (view, link),
            );
        h.run_steps(2);

        // A name with special characters, which match themselves.
        let name = h.get_by_role_and_label(Role::TextInput, tr(i18n::KEY_NAME));
        name.focus();
        name.type_text("user:*");
        h.run_steps(2);
        h.get_by_label(tr(i18n::SEARCH)).click();
        h.run_steps(2);
        assert_eq!(
            scans(&mut worker),
            [(r"*user:\**".to_owned(), Narrowing::default())]
        );

        // Choosing the type searches at once.
        h.get_by_role_and_label(Role::ComboBox, tr(i18n::KEY_TYPE))
            .click();
        h.run_steps(2);
        h.get_by_label("hash").click();
        h.run_steps(2);
        let hash = Narrowing {
            kind: Some(Kind::Hash),
            expiry: Expiry::Any,
        };
        assert_eq!(
            scans(&mut worker),
            [(r"*user:\**".to_owned(), hash.clone())]
        );

        // An expiry with an amount waits for it.
        h.state_mut().0.bar.expiry = ExpiryChoice::Within;
        h.run_steps(2);
        assert!(scans(&mut worker).is_empty());
        h.get_by_label(tr(i18n::INCOMPLETE));
        let amount = h.get_by_label(tr(i18n::VALUE_HINT));
        amount.focus();
        amount.type_text("5");
        h.run_steps(2);
        h.key_press(Key::Enter);
        h.run_steps(2);
        let soon = Narrowing {
            kind: Some(Kind::Hash),
            expiry: Expiry::Within(18_000),
        };
        assert_eq!(
            scans(&mut worker),
            [(r"*user:\**".to_owned(), soon.clone())]
        );

        // The pattern of the name, written by hand. Type and expiry stay.
        h.get_by_label(tr(i18n::WRITE_PATTERN)).click();
        h.run_steps(2);
        assert!(!h.state().0.bar.visual);
        assert_eq!(h.state().0.pattern, r"*user:\**");
        h.state_mut().0.pattern = "user:?".into();
        h.get_by_label(tr(i18n::SEARCH)).click();
        h.run_steps(2);
        assert_eq!(scans(&mut worker), [("user:?".to_owned(), soon.clone())]);

        // Going back asks first, since `?` can't be written with the name alone.
        h.get_by_label(tr(i18n::VISUAL_FILTER)).click();
        h.run_steps(2);
        h.get_by_label(tr(i18n::LEAVE_SQL_TITLE));
        h.get_by_label(tr(i18n::LEAVE_SQL)).click();
        h.run_steps(2);
        assert!(h.state().0.bar.visual);
        assert_eq!(scans(&mut worker), [(r"*user:\**".to_owned(), soon)]);

        // A pattern that the name can write goes back without asking.
        h.get_by_label(tr(i18n::WRITE_PATTERN)).click();
        h.run_steps(2);
        h.state_mut().0.pattern = "pedido:*".into();
        h.get_by_label(tr(i18n::VISUAL_FILTER)).click();
        h.run_steps(2);
        let bar = &h.state().0.bar;
        assert!(bar.visual && bar.leave.is_none());
        assert_eq!(
            (bar.filter.name_op, bar.filter.name.as_str()),
            (NameOp::StartsWith, "pedido:")
        );
    }
    /// Measurement: `cargo test --release -p thunderdb -- --ignored --nocapture timing`.
    #[test]
    #[ignore = "measurement"]
    fn timing_of_the_view_with_a_million_keys() {
        for mode in [ViewMode::List, ViewMode::Tree] {
            let viewpoint = Arc::new(Viewpoint::default());
            let mut index = Index::new(":");
            index.set_mode(mode);
            index.add(&block((0..1_000_000).map(|n| format!("app:{n}"))));
            index.build(&viewpoint);
            index.toggle(b"app:");
            let mut view = KeysView::new(Arc::clone(&viewpoint), false);
            view.keys_arrived(index.build(&viewpoint));
            let mut h = harness(view);
            h.run_steps(5);
            let (mut total, mut worst, mut swap) = (0.0, 0.0f64, 0.0f64);
            for frame in 0..300 {
                h.state_mut()
                    .0
                    .list
                    .scroll
                    .set_top(f64::from(frame) * 3001.0);
                let start = Instant::now();
                h.step();
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                total += ms;
                worst = worst.max(ms);
                if frame % 20 == 0 {
                    index.add(&block([format!("app:{frame}x")]));
                    let next = index.build(&viewpoint);
                    let start = Instant::now();
                    h.state_mut().0.keys_arrived(next);
                    swap = swap.max(start.elapsed().as_secs_f64() * 1000.0);
                }
            }
            println!(
                "{mode:?}: frame {:.2} ms mean, {worst:.2} max; switch view {swap:.3} ms max",
                total / 300.0
            );
        }
    }

    #[test]
    fn remaining_time() {
        assert_eq!(remaining(5), "5 s");
        assert_eq!(remaining(725), "12 min 5 s");
        assert_eq!(remaining(7260), "2 h 1 min");
        assert_eq!(remaining(273_600), "3 d 4 h");
    }
}
