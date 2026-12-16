//! Value viewer: text, formatted JSON and hex.

use std::sync::Arc;

use eframe::egui::{Id, Stroke, Ui, pos2, text::LayoutJob};
use thunderdb_core::json::{self, TokenKind};
use thunderdb_core::value::{ValueDoc, ValueView};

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
}

impl ValueViewer {
    /// The document arrives already prepared: building it is the logic's job, not the interface's.
    pub fn set(&mut self, doc: Arc<ValueDoc>) {
        // The view chosen by hand is kept while the new value allows it.
        self.view = self.view.filter(|v| available(&doc, *v));
        self.doc = Some(doc);
        self.list = ListState::default();
    }

    pub fn show(&mut self, ui: &mut Ui, id: Id) {
        let Some(doc) = self.doc.clone() else {
            ui.centered_and_justified(|ui| ui.weak(tr(i18n::EMPTY_VALUE)));
            return;
        };
        let mut view = self.view.unwrap_or_else(|| doc.best_view());
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            for (option, name) in [
                (ValueView::Json, "JSON"),
                (ValueView::Text, tr(i18n::TEXT)),
                (ValueView::Hex, "Hex"),
            ] {
                ui.add_enabled_ui(available(&doc, option), |ui| {
                    if ui.selectable_label(view == option, name).clicked() {
                        view = option;
                        self.view = Some(option);
                        self.list = ListState::default();
                    }
                });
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
        let total = text.map_or_else(|| doc.hex_len(), |t| t.len());
        let gutter = 16.0 + 7.5 * (total.max(1).ilog10() as f32 + 1.0);
        let spec = ListSpec {
            rect: ui.available_rect_before_wrap(),
            row_height: ROW,
            total,
            content_width: gutter + CHAR * text.map_or(80, |t| t.longest() + 2) as f32,
            highlight: true,
        };
        let out = self.list.show(ui, id, &spec, |painter, view, row| {
            let rect = view.row_rect(row);
            let x = rect.left() + gutter - view.x;
            let y = rect.top() + 1.0;
            let job = match text {
                Some(doc) => {
                    let (line, continuation) = doc.line(row);
                    if json_view {
                        json_job(line, continuation, p)
                    } else {
                        LayoutJob::simple_singleline(
                            line.replace('\t', "    "),
                            theme::mono(),
                            p.ink,
                        )
                    }
                }
                None => LayoutJob::simple_singleline(doc.hex_line(row), theme::mono(), p.ink),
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
        if out.copy
            && let Some(row) = self.list.selected
        {
            let line = text.map_or_else(|| doc.hex_line(row), |t| t.line(row).0.to_owned());
            ui.ctx().copy_text(line);
        }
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
    use super::size_label;

    #[test]
    fn sizes() {
        assert_eq!(size_label(512), "512 B");
        assert_eq!(size_label(1536), "1,5 KB");
        assert_eq!(size_label(5 << 30), "5,0 GB");
    }
}
