//! Documents as cards, as JSON or as a tree (Compass style), with edit, copy, clone and
//! delete buttons on each one.
//!
//! All rows are the same height, so the list is virtualized like the table: only what is
//! visible is drawn. A card is a stretch of rows with a gap before and after.

use std::sync::Arc;

use eframe::egui::{
    Color32, CornerRadius, FontId, Id, Painter, Pos2, Rect, Stroke, StrokeKind, Ui, pos2,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};
use thunderdb_core::json::{TokenKind, highlight};
use thunderdb_mongo::bson::Document;
use thunderdb_mongo::docs::Page;
use thunderdb_mongo::view::{self, Kind, Open, TreeLine};

use crate::i18n::{self, number, tr};
use crate::theme::{self, Palette, palette};
use crate::widgets::icons;
use crate::widgets::list::{ListSpec, ListState};

const ROW: f32 = 21.0;
const INDENT: f32 = 16.0;
const BUTTON: f32 = 24.0;
/// Gap row between cards.
const GAP: u32 = u32::MAX;
/// "N more lines" row at the end of a cut JSON.
const MORE: u32 = u32::MAX - 1;

/// How documents are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DocView {
    #[default]
    Table,
    Json,
    Tree,
}

impl DocView {
    pub const ALL: [DocView; 3] = [DocView::Table, DocView::Json, DocView::Tree];

    /// Name it's saved with in the profile's preferences.
    pub fn key(self) -> &'static str {
        match self {
            DocView::Table => "table",
            DocView::Json => "json",
            DocView::Tree => "tree",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.key() == key)
    }

    pub fn label(self) -> &'static str {
        tr(match self {
            DocView::Table => i18n::MG_VIEW_TABLE,
            DocView::Json => i18n::MG_VIEW_JSON,
            DocView::Tree => i18n::MG_VIEW_TREE,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardAction {
    Open(usize),
    Edit(usize),
    Copy(usize),
    Clone(usize),
    Delete(usize),
}

#[derive(Clone, Copy)]
struct Row {
    doc: u32,
    item: u32,
}

#[derive(Default)]
pub struct Cards {
    list: ListState,
    rows: Vec<Row>,
    /// First row (not counting the gap) of each document.
    starts: Vec<usize>,
    tree: Vec<Vec<TreeLine>>,
    open: Open,
    built: Option<(u64, DocView)>,
    dirty: bool,
}

impl Cards {
    fn build(&mut self, page: &Page, run: u64, view: DocView) {
        if self.built == Some((run, view)) && !self.dirty {
            return;
        }
        if self.built.is_some_and(|(r, _)| r != run) {
            self.open.clear();
            self.list = ListState::default();
        }
        self.built = Some((run, view));
        self.dirty = false;
        if view == DocView::Tree {
            self.tree = view::tree_lines(&page.docs, &self.open);
        }
        self.rows.clear();
        self.starts.clear();
        self.rows.push(Row { doc: 0, item: GAP });
        for doc in 0..page.docs.len() {
            let d = u32::try_from(doc).unwrap_or(u32::MAX);
            self.starts.push(self.rows.len());
            let (lines, hidden) = match view {
                DocView::Tree => (self.tree.get(doc).map_or(0, Vec::len), 0),
                _ => page
                    .json
                    .get(doc)
                    .map_or((0, 0), |j| (j.lines.len(), j.hidden)),
            };
            for item in 0..lines.max(1) {
                let item = u32::try_from(item).unwrap_or(0);
                self.rows.push(Row { doc: d, item });
            }
            if hidden > 0 {
                self.rows.push(Row { doc: d, item: MORE });
            }
            self.rows.push(Row { doc: d, item: GAP });
        }
    }

    /// Draws the cards. `editable` shows edit, clone and delete.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        id: Id,
        page: &Page,
        run: u64,
        view: DocView,
        editable: bool,
    ) -> Option<CardAction> {
        self.build(page, run, view);
        let p = palette(ui);
        let mut spec = ListSpec::fill(ui, ROW, self.rows.len());
        spec.highlight = false;
        let rows = &self.rows;
        let starts = &self.starts;
        let tree = &self.tree;
        let hover = ui.input(|i| i.pointer.hover_pos());
        let mut hovered_doc = None;
        let mut buttons: Vec<(Rect, CardAction)> = Vec::new();
        let out = self.list.show(ui, id, &spec, |painter, viewport, row| {
            let Some(r) = rows.get(row).copied() else {
                return;
            };
            let rect = viewport.row_rect(row);
            let doc = r.doc as usize;
            let card = card_rect(viewport.rect, rect, row, starts, rows, doc);
            if r.item == GAP {
                return;
            }
            let is_first = starts.get(doc) == Some(&row);
            let hovering = hover.is_some_and(|h| card.contains(h));
            if hovering {
                hovered_doc = Some(doc);
            }
            if is_first || row == viewport.rows.start {
                // The card is painted once, from its first visible row.
                painter.rect_filled(card, CornerRadius::same(theme::RADIUS + 1), p.panel);
                let stroke = if hovering { p.muted } else { p.line };
                painter.rect_stroke(
                    card,
                    CornerRadius::same(theme::RADIUS + 1),
                    Stroke::new(1.0, stroke),
                    StrokeKind::Inside,
                );
            }
            let text_rect = Rect::from_min_max(
                pos2(card.left() + 14.0, rect.top()),
                pos2(card.right() - 12.0, rect.bottom()),
            );
            match (view, r.item) {
                (_, MORE) => {
                    let hidden = page.json.get(doc).map_or(0, |j| j.hidden);
                    let text = format!("… {} {}", number(hidden), tr(i18n::MG_MORE_LINES));
                    paint_job(
                        painter,
                        text_rect,
                        simple(&text, p.muted, text_rect.width()),
                    );
                }
                (DocView::Tree, item) => {
                    if let Some(line) = tree.get(doc).and_then(|t| t.get(item as usize)) {
                        tree_line(painter, text_rect, line, p);
                    }
                }
                (_, item) => {
                    if let Some(json) = page.json.get(doc) {
                        let job = json_line(json.line(item as usize), p, text_rect.width());
                        paint_job(painter, text_rect, job);
                    }
                }
            }
            if is_first && hovering {
                let mut x = card.right() - 8.0 - BUTTON;
                let mut actions = vec![
                    (&icons::COPY, CardAction::Copy(doc), tr(i18n::COPY)),
                    (&icons::EDIT, CardAction::Edit(doc), tr(i18n::MG_EDIT_DOC)),
                    (
                        &icons::CLONE,
                        CardAction::Clone(doc),
                        tr(i18n::MG_CLONE_DOC),
                    ),
                    (
                        &icons::TRASH,
                        CardAction::Delete(doc),
                        tr(i18n::MG_DELETE_DOC),
                    ),
                ];
                if !editable {
                    actions.truncate(1);
                }
                for (icon, action, _) in actions.into_iter().rev() {
                    let at = Rect::from_min_size(
                        pos2(x, rect.center().y - BUTTON / 2.0 + 2.0),
                        vec2(BUTTON, BUTTON),
                    );
                    let over = hover.is_some_and(|h| at.contains(h));
                    painter.rect_filled(
                        at,
                        CornerRadius::same(theme::RADIUS),
                        if over { p.hover } else { p.raised },
                    );
                    let color = if over { p.ink } else { p.muted };
                    icons::paint(painter, at.shrink(5.0), icon, color);
                    buttons.push((at, action));
                    x -= BUTTON + 4.0;
                }
            }
        });
        let mut action = None;
        if let Some((row, pos)) = out.clicked
            && let Some(r) = self.rows.get(row).copied()
        {
            if let Some((_, a)) = buttons.iter().find(|(at, _)| at.contains(pos)) {
                action = Some(*a);
            } else if view == DocView::Tree
                && let Some(line) = self
                    .tree
                    .get(r.doc as usize)
                    .and_then(|t| t.get(r.item as usize))
                && line.kind.expandable()
            {
                let key = (line.doc, line.path.clone());
                if !self.open.remove(&key) {
                    self.open.insert(key);
                }
                self.dirty = true;
            }
        }
        if let Some(row) = out.opened
            && let Some(r) = self.rows.get(row)
            && r.item != GAP
            && action.is_none()
        {
            action = Some(CardAction::Open(r.doc as usize));
        }
        // The buttons' tooltips.
        if let Some(h) = hover
            && let Some((_, a)) = buttons.iter().find(|(at, _)| at.contains(h))
        {
            let text = match a {
                CardAction::Copy(_) => tr(i18n::COPY),
                CardAction::Edit(_) => tr(i18n::MG_EDIT_DOC),
                CardAction::Clone(_) => tr(i18n::MG_CLONE_DOC),
                CardAction::Delete(_) => tr(i18n::MG_DELETE_DOC),
                CardAction::Open(_) => "",
            };
            out.response.clone().on_hover_text_at_pointer(text);
        }
        if hovered_doc.is_some() {
            ui.ctx().request_repaint();
        }
        action
    }
}

/// Rectangle of `doc`'s card, even if it starts or ends outside the view.
fn card_rect(
    area: Rect,
    rect: Rect,
    row: usize,
    starts: &[usize],
    rows: &[Row],
    doc: usize,
) -> Rect {
    let first = starts.get(doc).copied().unwrap_or(row);
    let last = starts
        .get(doc + 1)
        .map_or(rows.len().saturating_sub(1), |next| next - 1)
        .saturating_sub(1);
    let offset = |r: usize| (r as f64 - row as f64) as f32 * ROW;
    let top = rect.top() + offset(first) - 5.0;
    let bottom = rect.top() + offset(last) + ROW + 5.0;
    Rect::from_min_max(
        pos2(area.left() + 10.0, top),
        pos2(area.right() - 10.0, bottom),
    )
}

fn paint_job(painter: &Painter, rect: Rect, job: LayoutJob) {
    let galley = painter.layout_job(job);
    let y = rect.center().y - galley.size().y / 2.0;
    painter.galley(
        Pos2::new(rect.left(), y.round()),
        galley,
        Color32::PLACEHOLDER,
    );
}

fn font() -> FontId {
    theme::mono()
}

fn simple(text: &str, color: Color32, width: f32) -> LayoutJob {
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat::simple(font(), color));
    job.wrap = TextWrapping::truncate_at_width(width.max(1.0));
    job
}

pub(super) fn kind_color(kind: Kind, p: &Palette) -> Color32 {
    match kind {
        Kind::String => p.string,
        Kind::Number => p.number,
        Kind::Bool => p.accent_ink,
        Kind::Null | Kind::Object | Kind::Array => p.muted,
        Kind::ObjectId => p.special,
        Kind::Date => p.key,
        Kind::Other => p.ink,
    }
}

fn tree_line(painter: &Painter, rect: Rect, line: &TreeLine, p: &Palette) {
    let x = rect.left() + f32::from(line.depth) * INDENT;
    if line.kind.expandable() {
        let at = Rect::from_center_size(pos2(x + 6.0, rect.center().y), vec2(12.0, 12.0));
        let icon = if line.open {
            &icons::CHEVRON_DOWN
        } else {
            &icons::CHEVRON_RIGHT
        };
        icons::paint(painter, at, icon, p.muted);
    }
    let x = x + 16.0;
    let width = (rect.right() - x).max(1.0);
    let mut job = LayoutJob::default();
    job.append(&line.key, 0.0, TextFormat::simple(font(), p.ink));
    job.append(": ", 0.0, TextFormat::simple(font(), p.muted));
    job.append(
        &line.value,
        0.0,
        TextFormat::simple(font(), kind_color(line.kind, p)),
    );
    job.wrap = TextWrapping::truncate_at_width(width);
    paint_job(
        painter,
        Rect::from_min_max(pos2(x, rect.top()), rect.max),
        job,
    );
}

fn json_line(text: &str, p: &Palette, width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut done = 0;
    let mut add = |part: &str, color: Color32| {
        if !part.is_empty() {
            job.append(part, 0.0, TextFormat::simple(font(), color));
        }
    };
    for (range, kind) in highlight(text) {
        if range.start < done || range.end > text.len() {
            continue;
        }
        add(&text[done..range.start], p.ink);
        let color = match kind {
            TokenKind::Key => p.key,
            TokenKind::String => p.string,
            TokenKind::Number | TokenKind::Literal => p.number,
            TokenKind::Punctuation => p.muted,
        };
        add(&text[range.clone()], color);
        done = range.end;
    }
    add(&text[done..], p.ink);
    job.wrap = TextWrapping::truncate_at_width(width.max(1.0));
    job
}

/// The document without `_id`, as JSON, for the clone dialog.
pub fn clone_text(doc: &Arc<Document>) -> String {
    thunderdb_mongo::docs::pretty(&view::without_id(doc))
}
