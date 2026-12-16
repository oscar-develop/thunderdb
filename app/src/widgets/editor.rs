//! Code editor with highlighting and line numbers.

use std::ops::Range;

use eframe::egui::{
    Align2, Color32, Context, Frame, Id, Margin, ScrollArea, TextBuffer, TextEdit, TextFormat, Ui,
    pos2,
    text::{CCursor, CCursorRange, LayoutJob},
    text_edit::{TextEditOutput, TextEditState},
};

use crate::theme::{self, Palette, palette};

/// Above this size colouring stops: redoing the layout on every keystroke would be noticeable.
const MAX_HIGHLIGHT: usize = 200_000;
const GUTTER: i8 = 44;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Key,
    String,
    Number,
    Muted,
}

impl Style {
    fn color(self, p: &Palette) -> Color32 {
        match self {
            Self::Key => p.key,
            Self::String => p.string,
            Self::Number => p.number,
            Self::Muted => p.muted,
        }
    }
}

/// Returns the coloured stretches, sorted and without overlapping.
pub type Highlighter = fn(&str) -> Vec<(Range<usize>, Style)>;

pub struct CodeEditor {
    pub text: String,
    highlighter: Highlighter,
    /// Last layout: the text almost never changes from one frame to the next.
    cache: Option<(bool, LayoutJob)>,
}

impl CodeEditor {
    pub fn new(text: String, highlighter: Highlighter) -> Self {
        Self {
            text,
            highlighter,
            cache: None,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, id: Id) -> TextEditOutput {
        let p = palette(ui);
        let dark = ui.visuals().dark_mode;
        let Self {
            text,
            highlighter,
            cache,
        } = self;
        let mut layouter = |ui: &Ui, buffer: &dyn TextBuffer, _wrap: f32| {
            let text = buffer.as_str();
            let stale = cache
                .as_ref()
                .is_none_or(|(d, job)| *d != dark || job.text != text);
            if stale {
                *cache = Some((dark, layout(text, *highlighter, p)));
            }
            let job = cache.as_ref().map(|c| c.1.clone()).unwrap_or_default();
            ui.fonts_mut(|f| f.layout_job(job))
        };
        Frame::new()
            .fill(p.bg)
            .show(ui, |ui| {
                let rows = (ui.available_height() / 17.0) as usize;
                ScrollArea::both()
                    .id_salt(id)
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let output = TextEdit::multiline(text)
                            .id(id)
                            .code_editor()
                            .frame(Frame::new().inner_margin(Margin {
                                left: GUTTER,
                                right: 8,
                                top: 8,
                                bottom: 8,
                            }))
                            .desired_width(f32::INFINITY)
                            .desired_rows(rows)
                            .layouter(&mut layouter)
                            .show(ui);
                        line_numbers(ui, &output, p);
                        output
                    })
                    .inner
            })
            .inner
    }
}

fn layout(text: &str, highlighter: Highlighter, p: &Palette) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let mut add = |part: &str, color| {
        if !part.is_empty() {
            job.append(part, 0.0, TextFormat::simple(theme::mono(), color));
        }
    };
    let mut done = 0;
    if text.len() <= MAX_HIGHLIGHT {
        for (range, style) in highlighter(text) {
            add(&text[done..range.start], p.ink);
            done = range.end;
            add(&text[range], style.color(p));
        }
    }
    add(&text[done..], p.ink);
    job
}

fn line_numbers(ui: &Ui, output: &TextEditOutput, p: &Palette) {
    let clip = ui.clip_rect();
    let painter = ui.painter();
    let x = output.galley_pos.x - 12.0;
    let mut number = 1;
    let mut starts_line = true;
    for row in &output.galley.rows {
        let y = output.galley_pos.y + row.pos.y;
        if y > clip.bottom() {
            break;
        }
        if starts_line && y + 20.0 > clip.top() {
            painter.text(
                pos2(x, y + 1.0),
                Align2::RIGHT_TOP,
                number,
                theme::small(),
                p.muted,
            );
        }
        starts_line = row.ends_with_newline;
        number += usize::from(starts_line);
    }
}

/// JSON highlighting for the value editors.
pub fn highlight_json(text: &str) -> Vec<(Range<usize>, Style)> {
    use thunderdb_core::json::{TokenKind, highlight};
    highlight(text)
        .into_iter()
        .map(|(range, kind)| {
            let style = match kind {
                TokenKind::Key => Style::Key,
                TokenKind::String => Style::String,
                TokenKind::Number | TokenKind::Literal => Style::Number,
                TokenKind::Punctuation => Style::Muted,
            };
            (range, style)
        })
        .collect()
}

/// Character index (what egui uses) of a byte position.
pub fn char_index(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    text[..byte].chars().count()
}

/// Byte position of a character index.
pub fn byte_index(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(at, _)| at)
}

/// Current selection in bytes, sorted. `None` if the editor has no cursor.
pub fn selection(text: &str, output: &TextEditOutput) -> Option<Range<usize>> {
    let range = output.cursor_range?.as_sorted_char_range();
    Some(byte_index(text, range.start.0)..byte_index(text, range.end.0))
}

/// Sets the cursor (or a selection, in bytes) and gives the editor focus.
pub fn select(ctx: &Context, id: Id, text: &str, range: Range<usize>) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    let start = CCursor::new(char_index(text, range.start));
    let end = CCursor::new(char_index(text, range.end));
    state
        .cursor
        .set_char_range(Some(CCursorRange::two(start, end)));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}
