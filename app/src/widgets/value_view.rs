//! Value viewer: text, formatted JSON and hex.

use std::sync::Arc;

use std::ops::Range;

use eframe::egui::{Id, Painter, Rect, Stroke, Ui, pos2, text::LayoutJob};
use thunderdb_core::json::{self, TokenKind};
use thunderdb_core::value::{ValueDoc, ValueView};

use super::controls;
use super::list::{ListSpec, ListState};
use crate::i18n::{self, tr};
use crate::theme::{self, Palette, palette};

const ROW: f32 = 18.0;
/// Approximate width of a character of the monospace font.
pub const CHAR: f32 = 7.6;

#[derive(Default)]
pub struct ValueViewer {
    doc: Option<Arc<ValueDoc>>,
    view: Option<ValueView>,
    list: ListState,
    /// Text chosen by dragging: from `anchor` to `head`, each a row and a character.
    chosen: Option<Chosen>,
    /// The row under the pointer when the context menu opened.
    menu_row: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Chosen {
    anchor: (usize, usize),
    head: (usize, usize),
}

impl Chosen {
    fn ordered(self) -> ((usize, usize), (usize, usize)) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// Characters chosen in `row` (`usize::MAX` is past the end of the line).
    fn cols(self, row: usize) -> Option<Range<usize>> {
        let ((r0, c0), (r1, c1)) = self.ordered();
        if row < r0 || row > r1 || self.anchor == self.head {
            return None;
        }
        let start = if row == r0 { c0 } else { 0 };
        let end = if row == r1 { c1 } else { usize::MAX };
        Some(start..end)
    }
}

impl ValueViewer {
    /// The document arrives already prepared: building it is the logic's job, not the interface's.
    pub fn set(&mut self, doc: Arc<ValueDoc>) {
        // The view chosen by hand is kept while the new value allows it.
        self.view = self.view.filter(|v| available(&doc, *v));
        self.doc = Some(doc);
        self.list = ListState::default();
        self.chosen = None;
    }

    pub fn show(&mut self, ui: &mut Ui, id: Id) {
        let Some(doc) = self.doc.clone() else {
            ui.centered_and_justified(|ui| ui.weak(tr(i18n::EMPTY_VALUE)));
            return;
        };
        let mut view = self.view.unwrap_or_else(|| doc.best_view());
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            let mut views = vec![
                (ValueView::Json, "JSON"),
                (ValueView::Text, tr(i18n::TEXT)),
                (ValueView::Hex, "Hex"),
            ];
            views.retain(|(option, _)| available(&doc, *option));
            if controls::segmented(ui, id.with("view"), &mut view, &views) {
                self.view = Some(view);
                self.list = ListState::default();
                self.chosen = None;
            }
            ui.weak(size_label(doc.bytes().len()));
            if ui.button(tr(i18n::COPY)).clicked() {
                let text = match view {
                    ValueView::Json => doc.json().map(|d| d.text().to_owned()),
                    ValueView::Text => doc.text().map(|d| d.text().to_owned()),
                    ValueView::Hex => {
                        Some(doc.bytes().iter().map(|b| format!("{b:02x}")).collect())
                    }
                };
                ui.ctx().copy_text(text.unwrap_or_default());
            }
        });

        let p = palette(ui);
        let text = match view {
            ValueView::Json => doc.json(),
            ValueView::Text => doc.text(),
            ValueView::Hex => None,
        };
        let json_view = view == ValueView::Json;
        // The line as it is drawn (tabs as four spaces), and whether it goes on a line that was
        // too long to show whole.
        let shown = |row: usize| -> (String, bool) {
            match text {
                Some(t) => {
                    let (line, continuation) = t.line(row);
                    if json_view {
                        (line.to_owned(), continuation)
                    } else {
                        (line.replace('\t', "    "), continuation)
                    }
                }
                None => (doc.hex_line(row), false),
            }
        };
        let total = text.map_or_else(|| doc.hex_len(), |t| t.len());
        let gutter = 16.0 + 7.5 * (total.max(1).ilog10() as f32 + 1.0);
        let char_w = ui.fonts_mut(|f| f.glyph_width(&theme::mono(), '0'));
        let spec = ListSpec {
            rect: ui.available_rect_before_wrap(),
            row_height: ROW,
            total,
            content_width: gutter + CHAR * text.map_or(80, |t| t.longest() + 2) as f32,
            highlight: true,
            drag: true,
        };
        let chosen = self.chosen;
        let out = self.list.show(ui, id, &spec, |painter, view, row| {
            let rect = view.row_rect(row);
            let x = rect.left() + gutter - view.x;
            let y = rect.top() + 1.0;
            let (line, continuation) = shown(row);
            if let Some(cols) = chosen.and_then(|c| c.cols(row)) {
                paint_chosen(
                    painter,
                    rect,
                    rect.left() + gutter - 4.0,
                    x,
                    &line,
                    cols,
                    char_w,
                    p,
                );
            }
            let job = if json_view {
                json_job(&line, continuation, p)
            } else {
                LayoutJob::simple_singleline(line, theme::mono(), p.ink)
            };
            if text.is_some() {
                let number =
                    LayoutJob::simple_singleline((row + 1).to_string(), theme::small(), p.muted);
                let galley = painter.layout_job(number);
                let nx = rect.left() + gutter - 10.0 - galley.size().x - view.x;
                painter.galley(pos2(nx, y + 1.0), galley, p.muted);
            }
            let galley = painter.layout_job(job);
            painter.galley(pos2(x, y), galley, p.ink);
        });

        // Choosing text by dragging.
        let origin = out.viewport.rect.left() + gutter - out.viewport.x;
        let response = &out.response;
        if response.drag_started()
            && let Some(start) = ui.input(|i| i.pointer.press_origin())
            && let Some(row) = out.viewport.row_at(start.y)
        {
            let col = col_at(start.x, origin, char_w, &shown(row).0);
            self.chosen = Some(Chosen {
                anchor: (row, col),
                head: (row, col),
            });
            response.request_focus();
        }
        if response.dragged()
            && self.chosen.is_some()
            && let Some(pos) = response.interact_pointer_pos()
        {
            // Past the top or the bottom: the list scrolls and the choice follows.
            let rect = out.viewport.rect;
            let scroll = &mut self.list.scroll;
            if pos.y < rect.top() + ROW {
                scroll.set_top((scroll.top() - 0.5).max(0.0));
                ui.ctx().request_repaint();
            } else if pos.y > rect.bottom() - ROW {
                scroll.set_top(scroll.top() + 0.5);
                ui.ctx().request_repaint();
            }
            let y = pos.y.clamp(rect.top() + 1.0, rect.bottom() - 1.0);
            if let Some(row) = out.viewport.row_at(y).filter(|r| *r < total)
                && let Some(chosen) = &mut self.chosen
            {
                chosen.head = (row, col_at(pos.x, origin, char_w, &shown(row).0));
            }
        }
        // A click (inside, or elsewhere but not in a menu) or Esc forgets the text chosen.
        let pressed_outside = ui.input(|i| {
            i.pointer.primary_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|pos| !out.viewport.rect.contains(pos))
        });
        if response.clicked()
            || (pressed_outside && !eframe::egui::Popup::is_any_open(ui.ctx()))
            || (response.has_focus() && ui.input(|i| i.key_pressed(eframe::egui::Key::Escape)))
        {
            self.chosen = None;
        }
        if response.secondary_clicked() {
            self.menu_row = out.clicked.map(|(row, _)| row);
        }
        let chosen_text = self.chosen.and_then(|c| {
            let ((r0, _), (r1, _)) = c.ordered();
            let mut out = String::new();
            for row in r0..=r1.min(total.saturating_sub(1)) {
                let (line, continuation) = shown(row);
                // A piece of a line that was too long goes on the same line.
                if row > r0 && !continuation {
                    out.push('\n');
                }
                if let Some(cols) = c.cols(row) {
                    out.extend(
                        line.chars()
                            .skip(cols.start)
                            .take(cols.end.saturating_sub(cols.start)),
                    );
                }
            }
            (!out.is_empty()).then_some(out)
        });
        if out.copy {
            if let Some(text) = &chosen_text {
                ui.ctx().copy_text(text.clone());
            } else if let Some(row) = self.list.selected {
                ui.ctx().copy_text(shown(row).0);
            }
        }
        let menu_row = self.menu_row;
        controls::context_menu(response, |ui| {
            if let Some(text) = &chosen_text
                && ui.button(tr(i18n::COPY_SELECTION)).clicked()
            {
                ui.ctx().copy_text(text.clone());
                ui.close();
            }
            if let Some(row) = menu_row
                && ui.button(tr(i18n::COPY_LINE)).clicked()
            {
                ui.ctx().copy_text(shown(row).0);
                ui.close();
            }
        });
        ui.painter().hline(
            spec.rect.x_range(),
            spec.rect.top(),
            Stroke::new(1.0, p.line),
        );
    }
}

fn available(doc: &ValueDoc, view: ValueView) -> bool {
    match view {
        ValueView::Json => doc.json().is_some(),
        ValueView::Text => doc.text().is_some(),
        ValueView::Hex => true,
    }
}

fn json_job(line: &str, continuation: bool, p: &Palette) -> LayoutJob {
    let mut job = LayoutJob {
        break_on_newline: false,
        ..Default::default()
    };
    let mut add = |text: &str, color| {
        job.append(
            text,
            0.0,
            eframe::egui::TextFormat::simple(theme::mono(), color),
        );
    };
    // Middle piece of a long string: it can't be interpreted on its own.
    if continuation {
        add(line, p.string);
        return job;
    }
    let mut done = 0;
    for (range, kind) in json::highlight(line) {
        add(&line[done..range.start], p.ink);
        done = range.end;
        let color = match kind {
            TokenKind::Key => p.key,
            TokenKind::String => p.string,
            TokenKind::Number | TokenKind::Literal => p.number,
            TokenKind::Punctuation => p.muted,
        };
        add(&line[range], color);
    }
    add(&line[done..], p.ink);
    job
}

/// The background of the characters `cols` of `line`, which starts at `x`; nothing left of
/// `clip_left` (the line numbers). A choice that goes on to the next line also covers the end of
/// this one.
#[allow(clippy::too_many_arguments)]
fn paint_chosen(
    painter: &Painter,
    rect: Rect,
    clip_left: f32,
    x: f32,
    line: &str,
    cols: Range<usize>,
    char_w: f32,
    p: &Palette,
) {
    let len = line.chars().count();
    let start = cols.start.min(len);
    let end = if cols.end == usize::MAX {
        len + 1
    } else {
        cols.end.min(len)
    };
    if end <= start {
        return;
    }
    let chosen = Rect::from_min_max(
        pos2(x + start as f32 * char_w, rect.top() + 1.0),
        pos2(x + end as f32 * char_w, rect.bottom() - 1.0),
    );
    let clip = Rect::from_min_max(pos2(clip_left, rect.top()), rect.max);
    painter
        .with_clip_rect(painter.clip_rect().intersect(clip))
        .rect_filled(chosen, 0.0, p.accent.gamma_multiply(0.35));
}

/// The character under `x` in `line`, which starts at `origin`.
fn col_at(x: f32, origin: f32, char_w: f32, line: &str) -> usize {
    let col = ((x - origin) / char_w).round().max(0.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let col = col as usize;
    col.min(line.chars().count())
}

pub fn size_label(bytes: usize) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        crate::i18n::decimal(format!("{value:.1} {}", UNITS[unit]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, Pos2};
    use egui_kittest::Harness;

    /// Drags across two lines of a text value and copies: the end of the first line and the start
    /// of the second come out, one per line.
    #[test]
    fn dragging_chooses_text_to_copy() {
        let line = "abcdefghijklmnopqrstuvwxyz";
        let value = format!("{line}\n").repeat(30);
        let doc = Arc::new(ValueDoc::new(value.into_bytes().into()));
        let id = Id::unique("value");
        let mut h = Harness::builder()
            .with_size(egui::vec2(500.0, 400.0))
            .build_ui_state(
                |ui, viewer: &mut ValueViewer| {
                    crate::theme::install(ui.ctx());
                    viewer.show(ui, id)
                },
                {
                    let mut viewer = ValueViewer::default();
                    viewer.set(doc);
                    viewer.view = Some(ValueView::Text);
                    viewer
                },
            );
        h.run_steps(2);
        h.drag_at(Pos2::new(140.0, 120.0));
        h.run_steps(2);
        h.hover_at(Pos2::new(110.0, 150.0));
        h.run_steps(2);
        h.drop_at(Pos2::new(110.0, 150.0));
        h.run_steps(2);
        h.event(egui::Event::Copy);
        h.step();
        let copied: Vec<String> = h
            .output()
            .platform_output
            .commands
            .iter()
            .filter_map(|c| match c {
                egui::OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            })
            .collect();
        let [text] = copied.as_slice() else {
            panic!("{copied:?}");
        };
        let lines: Vec<&str> = text.split('\n').collect();
        assert!(lines.len() >= 2, "{text:?}");
        assert!(line.ends_with(lines[0]) && !lines[0].is_empty(), "{text:?}");
        let last = lines[lines.len() - 1];
        assert!(line.starts_with(last) && !last.is_empty(), "{text:?}");
        assert!(lines[0].len() < line.len(), "{text:?}");
    }

    #[test]
    fn sizes() {
        assert_eq!(size_label(512), "512 B");
        assert_eq!(size_label(1536), "1,5 KB");
        assert_eq!(size_label(5 << 30), "5,0 GB");
    }
}
