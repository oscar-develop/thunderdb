//! Panel of the open key: contents, in pages, and changes.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    Align, Button, Frame, Id, Label, Layout, Margin, Panel, RichText, Spinner, TextEdit, Ui,
};
use thunderdb_core::link::RequestId;
use thunderdb_core::value::ValueDoc;
use thunderdb_core::{Text, UiError};
use thunderdb_redis::detail::{self as data, Bytes, Head, Item, Next, Page};
use thunderdb_redis::edit::{Change, number as score};
use thunderdb_redis::explorer::{KeyType, Ttl};
use thunderdb_redis::keys::display;
use thunderdb_redis::ops::After;
use thunderdb_redis::session::RedisCmd;

use super::forms::{Form, FormAction, MAX_EDIT, editable, remove_item};
use super::keys::{Link, describe_type, remaining};
use crate::i18n::{self, count, number, tr};
use crate::theme::palette;
use crate::widgets::confirm::Confirm;
use crate::widgets::icons;
use crate::widgets::table::{Cell, CellKind, Column, TableEvent, TableSource, TableState};
use crate::widgets::value_view::{ValueViewer, size_label};

/// Before this long the previous key is still shown: almost all of them open instantly.
const PATIENCE: Duration = Duration::from_millis(200);
/// Rows left to see when the next page is requested.
const AHEAD: usize = 300;
/// Bytes of a value looked at to paint its cell.
const PREVIEW: usize = 1000;

enum Body {
    Text(Arc<ValueDoc>),
    Items(Items),
    Unsupported,
}

struct Items {
    kind: KeyType,
    rows: Vec<Item>,
    next: Option<Next>,
    /// Redis cursors may repeat items. Empty in lists and streams.
    seen: HashSet<Bytes>,
}

struct Loaded {
    key: Bytes,
    head: Head,
    body: Body,
}

struct Opening {
    id: RequestId,
    key: Bytes,
    since: Instant,
}

pub struct DetailView {
    read_only: bool,
    opening: Option<Opening>,
    loaded: Option<Loaded>,
    error: Option<UiError>,
    /// Page or full string on its way.
    loading: Option<(RequestId, Instant)>,
    filter: String,
    table: TableState,
    columns: Vec<Column>,
    viewer: ValueViewer,
    /// Item shown by the viewer and the request preparing it.
    viewed: Option<(usize, Option<RequestId>)>,
    form: Option<Form>,
    confirm: Option<(Confirm, Bytes, Change)>,
    saving: Option<(RequestId, Bytes, Change)>,
    /// The form was closed without waiting: the reply isn't for whatever is there now.
    abandoned: bool,
    /// Key whose type or expiry changed: the list has to ask for them again.
    pub touched: Option<Bytes>,
}

impl DetailView {
    pub fn new(read_only: bool) -> Self {
        Self {
            read_only,
            opening: None,
            loaded: None,
            error: None,
            loading: None,
            filter: String::new(),
            table: TableState::default(),
            columns: Vec::new(),
            viewer: ValueViewer::default(),
            viewed: None,
            form: None,
            confirm: None,
            saving: None,
            abandoned: false,
            touched: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.loaded.is_some() || self.opening.is_some() || self.error.is_some()
    }

    pub fn is_dirty(&self) -> bool {
        self.form.as_ref().is_some_and(Form::is_dirty)
    }

    pub fn is_busy(&self) -> bool {
        self.saving.is_some()
    }

    pub fn open(&mut self, link: &Link, key: Bytes) {
        if self.current().is_none_or(|k| *k != key) {
            self.filter.clear();
        }
        self.load(link, key);
    }

    /// The one being shown or, if another is on its way, that one.
    fn current(&self) -> Option<&Bytes> {
        let opening = self.opening.as_ref().map(|o| &o.key);
        opening.or(self.loaded.as_ref().map(|l| &l.key))
    }

    fn load(&mut self, link: &Link, key: Bytes) {
        let id = link.send(RedisCmd::Open {
            key: key.clone(),
            filter: self.filter.trim().to_owned(),
        });
        let since = Instant::now();
        self.opening = Some(Opening { id, key, since });
        self.loading = None;
        self.error = None;
    }

    pub fn close(&mut self, link: &Link) {
        link.send(RedisCmd::CancelLoad);
        self.opening = None;
        self.loaded = None;
        self.loading = None;
        self.error = None;
    }

    pub fn create(&mut self) {
        self.form = Some(Form::create());
    }

    pub fn ask_delete(&mut self, key: Bytes) {
        let confirm = Confirm::new(
            tr(i18n::DELETE_KEY),
            tr(i18n::CANNOT_UNDO),
            tr(i18n::DELETE),
        )
        .code(display(&key));
        self.confirm = Some((confirm, key, Change::Delete));
    }

    // --- Replies

    pub fn opened(&mut self, id: RequestId, result: Result<data::Detail, UiError>) {
        let Some(opening) = self.opening.take_if(|o| o.id == id) else {
            return;
        };
        let (head, body) = match result {
            Ok(data::Detail::Found(head, body)) => (head, body),
            Ok(data::Detail::Gone) => {
                self.loaded = None;
                self.error = Some(UiError::new(
                    thunderdb_redis::edit::GONE,
                    display(&opening.key),
                ));
                return;
            }
            Err(e) => {
                self.loaded = None;
                self.error = Some(e);
                return;
            }
        };
        self.viewed = None;
        self.table = TableState::default();
        self.columns = columns(&head.kind);
        let body = match body {
            data::Body::Text(doc) => {
                self.viewer.set(Arc::clone(&doc));
                Body::Text(doc)
            }
            data::Body::Items(page) => {
                let mut items = Items {
                    kind: head.kind.clone(),
                    rows: Vec::new(),
                    next: None,
                    seen: HashSet::new(),
                };
                items.extend(page);
                Body::Items(items)
            }
            data::Body::Unsupported => Body::Unsupported,
        };
        self.loaded = Some(Loaded {
            key: opening.key,
            head,
            body,
        });
    }

    pub fn page_arrived(&mut self, id: RequestId, result: Result<Page, UiError>) {
        if self.loading.take_if(|l| l.0 == id).is_none() {
            return;
        }
        match (result, &mut self.loaded) {
            (Ok(page), Some(loaded)) => {
                if let Body::Items(items) = &mut loaded.body {
                    items.extend(page);
                }
            }
            (Err(e), _) => self.error = Some(e),
            _ => {}
        }
    }

    pub fn full_arrived(&mut self, id: RequestId, result: Result<Arc<ValueDoc>, UiError>) {
        if self.loading.take_if(|l| l.0 == id).is_none() {
            return;
        }
        match (result, &mut self.loaded) {
            (Ok(doc), Some(loaded)) => {
                loaded.head.len = doc.bytes().len() as u64;
                self.viewer.set(Arc::clone(&doc));
                loaded.body = Body::Text(doc);
            }
            (Err(e), _) => self.error = Some(e),
            _ => {}
        }
    }

    pub fn value_ready(&mut self, id: RequestId, doc: Arc<ValueDoc>) {
        if let Some((_, pending)) = &mut self.viewed
            && *pending == Some(id)
        {
            *pending = None;
            self.viewer.set(doc);
        }
    }

    pub fn saved(&mut self, link: &Link, id: RequestId, result: Result<After, UiError>) {
        let Some((_, key, change)) = self.saving.take_if(|s| s.0 == id) else {
            return;
        };
        let after = match result {
            Ok(after) => after,
            Err(e) => {
                match &mut self.form {
                    Some(form) if !self.abandoned => form.error = Some(e),
                    _ => self.error = Some(e),
                }
                return;
            }
        };
        if !self.abandoned {
            self.form = None;
        }
        self.error = None;
        self.touched = Some(key.clone());
        let is_current = self.current() == Some(&key);
        match (&change, after) {
            (Change::Create { .. }, _) => self.open(link, key),
            (Change::Rename(new), _) => self.open(link, new.clone()),
            (_, After::Gone) if is_current => self.close(link),
            (_, After::Found(head)) if is_current => {
                let patched = self.loaded.as_mut().is_some_and(|loaded| {
                    loaded.head = head;
                    match &mut loaded.body {
                        Body::Items(items) => items.patch(&change),
                        _ => matches!(change, Change::Expire(_)),
                    }
                });
                self.viewed = None;
                if !patched {
                    self.load(link, key);
                }
            }
            (_, After::Unknown) if is_current => self.load(link, key),
            _ => {}
        }
    }

    // --- Drawing

    pub fn dialogs(&mut self, ui: &Ui, link: &Link) {
        if self.saving.is_none()
            && let Some((confirm, ..)) = &mut self.confirm
            && let Some(accepted) = confirm.show(ui.ctx())
            && let Some((_, key, change)) = self.confirm.take()
            && accepted
        {
            self.save(link, key, change);
        }
        let Some(form) = &mut self.form else { return };
        let current = self.loaded.as_ref().map(|l| &l.key);
        let name = current.map(|k| display(k)).unwrap_or_default();
        match form.show(ui.ctx(), &name, self.saving.is_some()) {
            // Closing while saving doesn't undo it: it just stops waiting.
            Some(FormAction::Cancel) => {
                self.form = None;
                self.abandoned = true;
            }
            Some(FormAction::Submit { key, change }) => {
                if let Some(key) = key.or_else(|| current.cloned()) {
                    self.save(link, key, change);
                }
            }
            None => {}
        }
    }

    fn save(&mut self, link: &Link, key: Bytes, change: Change) {
        let id = link.send(RedisCmd::Edit {
            key: key.clone(),
            change: change.clone(),
        });
        self.saving = Some((id, key, change));
        self.abandoned = false;
    }

    pub fn ui(&mut self, ui: &mut Ui, link: &Link) {
        if let Some(opening) = &self.opening {
            let waited = opening.since.elapsed();
            if self.loaded.is_none() || waited > PATIENCE {
                self.waiting(ui, link, waited > PATIENCE);
                return;
            }
            ui.ctx().request_repaint_after(PATIENCE - waited);
        }
        // It's taken out for a moment so the view can be changed while drawing.
        let Some(loaded) = self.loaded.take() else {
            self.failed(ui, link);
            return;
        };
        let margin = Margin::symmetric(10, 6);
        let close = Panel::top("redis-detail-head")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| self.header(ui, link, &loaded))
            .inner;
        if let Some(e) = &self.error {
            let text = format!("{} {}", tr(e.title), e.detail);
            let color = palette(ui).error;
            let seen = Panel::bottom("redis-detail-error")
                .frame(Frame::new().inner_margin(margin))
                .show(ui, |ui| {
                    ui.colored_label(color, text);
                    ui.button(tr(i18n::CLOSE)).clicked()
                });
            if seen.inner {
                self.error = None;
            }
        }
        match &loaded.body {
            Body::Text(doc) => self.text(ui, link, &loaded, doc),
            Body::Items(items) => self.items(ui, link, &loaded, items),
            Body::Unsupported => {
                ui.centered_and_justified(|ui| ui.weak(tr(i18n::UNSUPPORTED_TYPE)));
            }
        }
        self.loaded = Some(loaded);
        if close {
            self.close(link);
        }
    }

    fn waiting(&mut self, ui: &mut Ui, link: &Link, long: bool) {
        if !long {
            ui.ctx().request_repaint_after(PATIENCE);
            return;
        }
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.35);
            ui.add(Spinner::new().size(20.0));
            if ui.button(tr(i18n::CANCEL)).clicked() {
                self.close(link);
            }
        });
    }

    fn failed(&mut self, ui: &mut Ui, link: &Link) {
        let Some(e) = self.error.clone() else {
            return;
        };
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.heading(tr(e.title));
            ui.label(&e.detail);
            ui.add_space(8.0);
            if ui.button(tr(i18n::CLOSE)).clicked() {
                self.close(link);
            }
        });
    }

    /// `true` if the panel closes.
    fn header(&mut self, ui: &mut Ui, link: &Link, loaded: &Loaded) -> bool {
        let p = palette(ui);
        let Loaded { key, head, .. } = loaded;
        let mut close = false;
        ui.horizontal(|ui| {
            let (name, color) = describe_type(&head.kind, p);
            ui.label(RichText::new(name).color(color));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = icons::icon_button(ui, &icons::CLOSE, tr(i18n::CLOSE)).clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let name = RichText::new(display(key)).font(crate::theme::semibold(13.5));
                    ui.add(Label::new(name).truncate());
                });
            });
        });
        ui.horizontal_wrapped(|ui| {
            let mut facts = match head.kind {
                KeyType::String => size_label(usize::try_from(head.len).unwrap_or(usize::MAX)),
                KeyType::Other(_) => String::new(),
                _ => count(head.len as usize, i18n::ITEM, i18n::ITEMS),
            };
            if let Some(memory) = head.memory {
                let memory = size_label(usize::try_from(memory).unwrap_or(usize::MAX));
                facts.push_str(&format!(" · {memory} {}", tr(i18n::IN_MEMORY)));
            }
            ui.weak(facts);
            let (left, ttl) = match head.ttl {
                Ttl::Forever => (None, tr(i18n::NEVER_EXPIRES).to_owned()),
                Ttl::Expires(at) => {
                    ui.ctx().request_repaint_after(Duration::from_secs(1));
                    let left = at.saturating_duration_since(Instant::now());
                    let text = format!("{} {}", tr(i18n::EXPIRES_IN), remaining(left.as_secs()));
                    (Some(left), text)
                }
            };
            if self.read_only {
                ui.weak(ttl);
            } else {
                let change = ui.button(ttl).on_hover_text(tr(i18n::CHANGE_EXPIRY));
                if change.clicked() {
                    self.form = Some(Form::expire(left));
                }
                if ui.button(tr(i18n::RENAME)).clicked() {
                    self.form = Some(Form::rename(key));
                }
                if ui.button(tr(i18n::DELETE)).clicked() {
                    self.ask_delete(key.clone());
                }
            }
            if ui.button(tr(i18n::RELOAD)).clicked() {
                self.load(link, key.clone());
            }
            if self.saving.is_some() && self.form.is_none() {
                ui.spinner();
            }
        });
        close
    }

    fn text(&mut self, ui: &mut Ui, link: &Link, loaded: &Loaded, doc: &Arc<ValueDoc>) {
        let partial = (doc.bytes().len() as u64) < loaded.head.len;
        if partial || !self.read_only {
            Panel::bottom("redis-detail-text")
                .frame(Frame::new().inner_margin(Margin::symmetric(10, 6)))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if !self.read_only {
                            let ready = !partial && editable(doc.bytes()).is_some();
                            if edit_button(ui, ready) {
                                self.form = Form::edit_text(doc.bytes().into());
                            }
                        }
                        if let Some((_, since)) = &self.loading {
                            ui.spinner();
                            ui.weak(format!("{} s", since.elapsed().as_secs()));
                            if ui.button(tr(i18n::CANCEL)).clicked() {
                                link.send(RedisCmd::CancelLoad);
                                self.loading = None;
                            }
                        } else if partial {
                            let shown = size_label(doc.bytes().len());
                            ui.colored_label(
                                palette(ui).accent_ink,
                                format!("{} {shown}", tr(i18n::ONLY_FIRST)),
                            );
                            if ui.button(tr(i18n::LOAD_ALL)).clicked() {
                                let id = link.send(RedisCmd::LoadFull(loaded.key.clone()));
                                self.loading = Some((id, Instant::now()));
                            }
                        }
                    });
                });
        }
        let id = Id::unique(("redis-text", ui.scope_id()));
        self.viewer.show(ui, id);
    }

    fn items(&mut self, ui: &mut Ui, link: &Link, loaded: &Loaded, items: &Items) {
        let selected = self.table.list.selected.and_then(|row| {
            let item = items.rows.get(row)?;
            Some((row, item))
        });
        Panel::top("redis-detail-tools")
            .frame(Frame::new().inner_margin(Margin::symmetric(10, 6)))
            .show(ui, |ui| self.tools(ui, link, loaded, items, selected));
        if let Some((row, item)) = selected {
            if self.viewed.is_none_or(|(shown, _)| shown != row) {
                let id = link.send(RedisCmd::View(item.value.clone()));
                self.viewed = Some((row, Some(id)));
            }
            let height = ui.available_height();
            Panel::bottom("redis-item")
                .resizable(true)
                .default_size(height * 0.4)
                .size_range(90.0..=(height - 120.0).max(90.0))
                .frame(Frame::new().inner_margin(Margin {
                    top: 6,
                    ..Margin::ZERO
                }))
                .show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    let id = Id::unique(("redis-item", ui.scope_id()));
                    self.viewer.show(ui, id);
                });
        }
        if items.rows.is_empty() && items.next.is_none() {
            ui.centered_and_justified(|ui| ui.weak(tr(i18n::NO_ITEMS)));
            return;
        }
        // The last column takes what's left, unless it was resized by hand.
        let others: f32 = self.columns.iter().map(|c| c.width).sum();
        if let [.., last] = self.columns.as_mut_slice()
            && last.width == 0.0
        {
            last.width = (ui.available_width() - others - 70.0).max(200.0);
        }
        let id = Id::unique(("redis-items", ui.scope_id()));
        let event = self.table.show(ui, id, &mut self.columns, None, items);
        if let Some(TableEvent::Open { row, .. }) = event
            && let Some(item) = items.rows.get(row)
            && self.can_edit(items)
        {
            self.form = Form::edit_item(items.kind.clone(), row, item.clone());
        }
        self.load_more(link, loaded, items);
    }

    /// Stream entries can't be changed, only added or deleted.
    fn can_edit(&self, items: &Items) -> bool {
        !self.read_only && items.kind != KeyType::Stream
    }

    /// Asks for the next page when the end of what was read gets close.
    fn load_more(&mut self, link: &Link, loaded: &Loaded, items: &Items) {
        let Some(next) = &items.next else { return };
        let scroll = &self.table.list.scroll;
        let bottom = scroll.top().max(0.0) as usize + scroll.page();
        let wanted = bottom + AHEAD >= items.rows.len();
        // An error is shown and not retried: it can be reloaded.
        let free = self.loading.is_none() && self.opening.is_none() && self.error.is_none();
        if wanted && free {
            let id = link.send(RedisCmd::More {
                key: loaded.key.clone(),
                next: next.clone(),
                filter: self.filter.trim().to_owned(),
                loaded: items.rows.len() as u64,
            });
            self.loading = Some((id, Instant::now()));
        }
    }

    fn tools(
        &mut self,
        ui: &mut Ui,
        link: &Link,
        loaded: &Loaded,
        items: &Items,
        selected: Option<(usize, &Item)>,
    ) {
        ui.horizontal_wrapped(|ui| {
            if matches!(
                items.kind,
                KeyType::Hash | KeyType::Set | KeyType::SortedSet
            ) {
                let hint = if items.kind == KeyType::Hash {
                    i18n::FIND_FIELD
                } else {
                    i18n::FIND_MEMBER
                };
                let filter = TextEdit::singleline(&mut self.filter)
                    .hint_text(tr(hint))
                    .desired_width(170.0);
                let filter = ui.add(filter).on_hover_text(tr(i18n::FIND_HELP));
                if filter.changed() {
                    self.load(link, loaded.key.clone());
                }
            }
            if !self.read_only {
                if ui.button(tr(i18n::ADD)).clicked() {
                    self.form = Some(Form::add(items.kind.clone()));
                }
                if items.kind != KeyType::Stream {
                    let ready = selected.is_some_and(|(_, i)| editable(&i.value).is_some());
                    if edit_button(ui, ready)
                        && let Some((row, item)) = selected
                    {
                        self.form = Form::edit_item(items.kind.clone(), row, item.clone());
                    }
                }
                let delete = Button::new(tr(i18n::DELETE_ITEM));
                if ui.add_enabled(selected.is_some(), delete).clicked()
                    && let Some((row, item)) = selected
                {
                    self.ask_remove(&loaded.key, items, row, item);
                }
            }
            let mut shown = number(items.rows.len());
            if self.filter.trim().is_empty() && items.next.is_some() {
                shown = format!("{shown} / {}", number(loaded.head.len as usize));
            }
            ui.weak(shown);
            // Almost every page arrives instantly: without this wait it would flicker.
            if let Some((_, since)) = self.loading {
                if since.elapsed() > PATIENCE || !self.filter.is_empty() {
                    ui.add(Spinner::new().size(14.0));
                } else {
                    ui.ctx().request_repaint_after(PATIENCE);
                }
            }
        });
    }

    fn ask_remove(&mut self, key: &Bytes, items: &Items, row: usize, item: &Item) {
        let mut what = preview(&item.value).into_owned();
        if !item.name.is_empty() {
            what = format!("{}: {what}", preview(&item.name));
        }
        if what.len() > 300 {
            what = what.chars().take(300).collect::<String>() + "…";
        }
        let confirm = Confirm::new(
            tr(i18n::DELETE_ITEM_TITLE),
            tr(i18n::CANNOT_UNDO),
            tr(i18n::DELETE),
        )
        .code(what);
        let change = remove_item(&items.kind, row, item);
        self.confirm = Some((confirm, key.clone(), change));
    }
}

/// Edit button that explains why it can't, if it can't.
fn edit_button(ui: &mut Ui, ready: bool) -> bool {
    let button = ui.add_enabled(ready, Button::new(tr(i18n::EDIT_VALUE)));
    let limit = format!("{} {}", tr(i18n::CANNOT_EDIT), size_label(MAX_EDIT));
    button.on_disabled_hover_text(limit).clicked()
}

fn columns(kind: &KeyType) -> Vec<Column> {
    let column = |title: Text, width, align_right| Column {
        title: tr(title).to_owned(),
        detail: String::new(),
        width,
        align_right,
    };
    match kind {
        KeyType::Hash => vec![
            column(i18n::FIELD, 200.0, false),
            column(i18n::VALUE, 0.0, false),
        ],
        KeyType::List => vec![
            column(i18n::INDEX, 90.0, true),
            column(i18n::VALUE, 0.0, false),
        ],
        KeyType::SortedSet => vec![
            column(i18n::SCORE, 130.0, true),
            column(i18n::MEMBER, 0.0, false),
        ],
        KeyType::Stream => vec![
            column(i18n::IDENTIFIER, 170.0, false),
            column(i18n::FIELDS, 0.0, false),
        ],
        _ => vec![column(i18n::MEMBER, 0.0, false)],
    }
}

/// Start of a value: painting a cell can't depend on its full size.
fn preview(value: &[u8]) -> Cow<'_, str> {
    let cut = &value[..value.len().min(PREVIEW)];
    if cut.len() < value.len()
        && let Err(e) = std::str::from_utf8(cut)
        && e.error_len().is_none()
    {
        return display(&cut[..e.valid_up_to()]);
    }
    display(cut)
}

impl TableSource for Items {
    fn rows(&self) -> usize {
        self.rows.len()
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let (kind, text) = match (&self.kind, column) {
            (KeyType::List, 0) => (CellKind::Number, row.to_string().into()),
            (KeyType::SortedSet, 0) => (CellKind::Number, preview(&self.rows[row].name)),
            (KeyType::Hash | KeyType::Stream, 0) => (CellKind::Text, preview(&self.rows[row].name)),
            _ => (CellKind::Text, preview(&self.rows[row].value)),
        };
        Cell { text, kind }
    }

    fn copy_text(&self, row: usize, column: usize) -> String {
        let item = &self.rows[row];
        match (&self.kind, column) {
            (KeyType::List, 0) => row.to_string(),
            (KeyType::Hash | KeyType::Stream | KeyType::SortedSet, 0) => {
                display(&item.name).into_owned()
            }
            _ => display(&item.value).into_owned(),
        }
    }
}

impl Items {
    /// What can't be repeated: the field or the member.
    fn identity<'a>(&self, item: &'a Item) -> Option<&'a Bytes> {
        match self.kind {
            KeyType::Hash => Some(&item.name),
            KeyType::Set | KeyType::SortedSet => Some(&item.value),
            _ => None,
        }
    }

    fn extend(&mut self, page: Page) {
        self.next = page.next;
        for item in page.items {
            let new = match self.identity(&item).cloned() {
                Some(identity) => self.seen.insert(identity),
                None => true,
            };
            if new {
                self.rows.push(item);
            }
        }
    }

    fn insert(&mut self, at: usize, item: Item) {
        if let Some(identity) = self.identity(&item).cloned() {
            self.seen.insert(identity);
        }
        self.rows.insert(at, item);
    }

    fn remove(&mut self, wanted: impl Fn(&Item) -> bool) -> Option<usize> {
        let at = self.rows.iter().position(wanted)?;
        let item = self.rows.remove(at);
        if let Some(identity) = self.identity(&item) {
            self.seen.remove(identity);
        }
        Some(at)
    }

    /// Reflects an already saved change without reading the key again, so as not to lose the place.
    /// `false` if it has to be read again.
    fn patch(&mut self, change: &Change) -> bool {
        let item = |name: &Bytes, value: &Bytes| Item {
            name: name.clone(),
            value: value.clone(),
        };
        match change {
            Change::Expire(_) => {}
            Change::Field { name, new, .. } => {
                let at = self.remove(|i| i.name == *name);
                if let Some(new) = new {
                    self.insert(at.unwrap_or(0), item(name, new));
                }
            }
            Change::Member { old, new } => {
                let at = old.as_ref().and_then(|o| self.remove(|i| i.value == *o));
                if let Some(new) = new {
                    self.insert(at.unwrap_or(0), item(&Bytes::default(), new));
                }
            }
            Change::Element { index, new, .. } => {
                let index = usize::try_from(*index).unwrap_or(usize::MAX);
                match (self.rows.get_mut(index), new) {
                    (Some(row), Some(new)) => row.value = new.clone(),
                    (Some(_), None) => {
                        self.rows.remove(index);
                    }
                    (None, _) => return false,
                }
            }
            Change::Push { value, front } => {
                if *front {
                    self.insert(0, item(&Bytes::default(), value));
                } else if self.next.is_none() {
                    self.rows.push(item(&Bytes::default(), value));
                }
            }
            Change::Scored { old, new } => {
                // With a filter they don't come sorted by score.
                let order = |i: &Item| score(&i.name).unwrap_or(f64::NAN);
                if !self.rows.is_sorted_by(|a, b| order(a) <= order(b)) {
                    return false;
                }
                if let Some((member, _)) = old {
                    self.remove(|i| i.value == *member);
                }
                if let Some((member, text)) = new {
                    let item = item(text, member);
                    let key = (order(&item), &**member);
                    let at = self.rows.partition_point(|i| (order(i), &*i.value) < key);
                    // Beyond what was read, it'll appear when it gets there.
                    if at < self.rows.len() || self.next.is_none() {
                        self.insert(at, item);
                    }
                }
            }
            Change::DropEntry(id) => {
                self.remove(|i| i.name == *id);
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;
    use egui_kittest::Harness;
    use thunderdb_core::link::link;

    fn b(text: &str) -> Bytes {
        text.as_bytes().into()
    }

    fn items(kind: KeyType, rows: &[(&str, &str)]) -> Items {
        let mut items = Items {
            kind,
            rows: Vec::new(),
            next: None,
            seen: HashSet::new(),
        };
        let row = |(name, value): &(&str, &str)| Item {
            name: b(name),
            value: b(value),
        };
        items.extend(Page {
            items: rows.iter().map(row).collect(),
            next: None,
        });
        items
    }

    fn shown(items: &Items) -> String {
        let text = |i: &Item| format!("{}={}", display(&i.name), display(&i.value));
        items.rows.iter().map(text).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn repeated_elements_are_shown_once() {
        let hash = items(KeyType::Hash, &[("a", "1"), ("b", "2"), ("a", "1")]);
        assert_eq!(shown(&hash), "a=1 b=2");
        let list = items(KeyType::List, &[("", "x"), ("", "x")]);
        assert_eq!(list.rows.len(), 2);
    }

    #[test]
    fn saved_changes_show_without_reading_again() {
        let mut hash = items(KeyType::Hash, &[("a", "1"), ("b", "2")]);
        let field = |name: &str, new: Option<&str>| Change::Field {
            name: b(name),
            old: None,
            new: new.map(b),
        };
        assert!(hash.patch(&field("b", Some("3"))) && hash.patch(&field("c", Some("4"))));
        assert!(hash.patch(&field("a", None)));
        assert_eq!(shown(&hash), "c=4 b=3");

        let mut zset = items(KeyType::SortedSet, &[("1", "a"), ("2", "b"), ("3", "c")]);
        let moved = Change::Scored {
            old: Some((b("a"), b("1"))),
            new: Some((b("a"), b("2.5"))),
        };
        assert!(zset.patch(&moved));
        assert_eq!(shown(&zset), "2=b 2.5=a 3=c");

        let mut list = items(KeyType::List, &[("", "x"), ("", "y")]);
        let element = Change::Element {
            index: 0,
            old: b("x"),
            new: None,
        };
        assert!(list.patch(&element));
        assert!(list.patch(&Change::Push {
            value: b("z"),
            front: true
        }));
        assert_eq!(shown(&list), "=z =y");
    }

    type State = (DetailView, Link);

    fn harness(view: DetailView) -> Harness<'static, State> {
        let (link, worker) = link(8, Arc::new(|| {}));
        std::mem::forget(worker);
        Harness::builder()
            .with_size(vec2(700.0, 800.0))
            .build_ui_state(
                |ui, (view, link): &mut State| {
                    crate::theme::install(ui.ctx());
                    if view.is_open() {
                        view.ui(ui, link);
                    }
                    view.dialogs(ui, link);
                },
                (view, link),
            )
    }

    fn opened(link: &Link, view: &mut DetailView, kind: KeyType, body: data::Body) {
        view.open(link, b("key"));
        let head = Head {
            kind,
            ttl: Ttl::Forever,
            len: 1_000_000,
            memory: None,
        };
        let id = view.opening.as_ref().unwrap().id;
        view.opened(id, Ok(data::Detail::Found(head, body)));
    }

    #[test]
    fn an_abandoned_save_does_not_touch_the_next_form() {
        let mut h = harness(DetailView::new(false));
        let (view, link) = h.state_mut();
        view.save(link, b("a"), Change::Delete);
        view.abandoned = true;
        view.create();
        let id = view.saving.as_ref().unwrap().0;
        view.saved(link, id, Ok(After::Gone));
        assert!(view.form.is_some() && view.saving.is_none());
    }

    fn frames(h: &mut Harness<'_, State>, name: &str, mut each: impl FnMut(&mut State, usize)) {
        h.run_steps(5);
        let (mut total, mut worst) = (0.0, 0.0f64);
        for frame in 0..300 {
            each(h.state_mut(), frame);
            let start = Instant::now();
            h.step();
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            total += ms;
            worst = worst.max(ms);
        }
        println!("{name}: {:.2} ms mean, {worst:.2} max", total / 300.0);
    }

    /// Measurement: `cargo test --release -p thunderdb -- --ignored --nocapture timing`.
    #[test]
    #[ignore = "measurement"]
    fn timing_of_a_million_fields_and_a_big_edit() {
        let mut h = harness(DetailView::new(false));
        let (view, link) = h.state_mut();
        let page = |from: usize, count: usize| Page {
            items: (from..from + count)
                .map(|n| Item {
                    name: format!("campo:{n}").into_bytes().into(),
                    value: format!("value {n}").into_bytes().into(),
                })
                .collect(),
            next: None,
        };
        opened(
            link,
            view,
            KeyType::Hash,
            data::Body::Items(page(0, 1_000_000)),
        );
        frames(&mut h, "hash de 1.000.000", |(view, _), frame| {
            view.table.list.scroll.set_top(frame as f64 * 3001.0);
        });
        let start = Instant::now();
        if let Some(Loaded {
            body: Body::Items(items),
            ..
        }) = &mut h.state_mut().0.loaded
        {
            items.extend(page(1_000_000, 1000));
        }
        println!("append a page: {:?}", start.elapsed());

        let line = "{\"name\": \"value\", \"list\": [1, 2, 3]}\n";
        let text = line.repeat(MAX_EDIT / line.len());
        h.state_mut().0.form = Form::edit_text(text.into_bytes().into());
        frames(&mut h, "edit the maximum, idle", |_, _| {});
        h.run_steps(5);
        let (mut total, mut worst) = (0.0, 0.0f64);
        for _ in 0..30 {
            h.event(eframe::egui::Event::Text("x".into()));
            let start = Instant::now();
            h.step();
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            total += ms;
            worst = worst.max(ms);
        }
        assert!(h.state().0.is_dirty(), "nothing was typed");
        println!(
            "edit the maximum, each letter: {:.2} ms mean, {worst:.2} max",
            total / 30.0
        );
    }

    #[test]
    fn long_values_are_cut_at_a_character() {
        let long = "ñ".repeat(PREVIEW);
        let cut = preview(&long.as_bytes()[1..]);
        assert!(cut.len() <= PREVIEW * 4);
        let cut = preview(long.as_bytes());
        assert!(long.starts_with(&*cut) && cut.len() >= PREVIEW - 1);
    }
}
