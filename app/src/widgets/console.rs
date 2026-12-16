//! Console: virtualized output and an input line with history.

use std::collections::VecDeque;
use std::ops::Range;

use eframe::egui::{
    Id, Key, Modifiers, Panel, RichText, TextEdit, Ui,
    text::{CCursor, CCursorRange, LayoutJob},
    vec2,
};
use thunderdb_core::history::{History, HistoryCursor};
use thunderdb_core::value::TextDoc;

use super::list::{ListSpec, ListState};
use super::scroll::VirtualScroll;
use super::suggest::{self, Row};
use super::value_view::CHAR;
use crate::i18n::{self, tr};
use crate::theme::{self, palette};

const ROW: f32 = 18.0;
const MAX_LINES: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Input,
    Output,
    Error,
}

/// A suggestion for the input line.
pub struct Suggestion {
    /// What replaces the word.
    pub insert: String,
    pub tag: &'static str,
    pub detail: &'static str,
}

/// Input line helpers: suggestions and the syntax of the typed command.
pub trait LineAssist {
    /// Bytes of the line that get replaced and what can go in their place.
    fn complete(&self, line: &str, cursor: usize) -> (Range<usize>, Vec<Suggestion>);
    /// The command's syntax, to show above the line.
    fn hint(&self, line: &str) -> Option<String>;
}

struct Popup {
    replace: Range<usize>,
    items: Vec<Suggestion>,
    selected: usize,
    /// It was moved with the arrows or opened with Ctrl+Space: Enter accepts instead of
    /// sending.
    chosen: bool,
}

#[derive(Default)]
pub struct Console {
    lines: VecDeque<(LineKind, String)>,
    input: String,
    cursor: HistoryCursor,
    list: ListState,
    longest: usize,
    wants_focus: bool,
    popup: Option<Popup>,
}

impl Console {
    pub fn push(&mut self, kind: LineKind, text: &str) {
        let doc = TextDoc::new(text.trim_end().to_owned());
        for i in 0..doc.len() {
            self.lines.push_back((kind, doc.line(i).0.to_owned()));
        }
        self.longest = self.longest.max(doc.longest());
        let extra = self.lines.len().saturating_sub(MAX_LINES);
        self.lines.drain(..extra);
        self.list.scroll.scroll_to_end();
    }

    /// Moves the cursor to the input line on the next frame.
    pub fn focus(&mut self) {
        self.wants_focus = true;
    }

    pub fn scroll(&mut self) -> &mut VirtualScroll {
        &mut self.list.scroll
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.longest = 0;
        self.list = ListState::default();
    }

    /// Returns the command when the user presses Enter. With `busy` typing can go on,
    /// but not sending.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        id: Id,
        prompt: &str,
        history: &History,
        busy: bool,
    ) -> Option<String> {
        self.show_with(ui, id, prompt, history, busy, None)
    }

    /// Like `show`, with suggestions and syntax.
    pub fn show_with(
        &mut self,
        ui: &mut Ui,
        id: Id,
        prompt: &str,
        history: &History,
        busy: bool,
        assist: Option<&dyn LineAssist>,
    ) -> Option<String> {
        let submitted = Panel::bottom(id.with("input"))
            .show(ui, |ui| {
                self.input_line(ui, id.with("text"), prompt, history, busy, assist)
            })
            .inner;

        let p = palette(ui);
        let spec = ListSpec {
            content_width: 16.0 + CHAR * self.longest as f32,
            ..ListSpec::fill(ui, ROW, self.lines.len())
        };
        let lines = &self.lines;
        let out = self.list.show(ui, id, &spec, |painter, view, row| {
            let Some((kind, text)) = lines.get(row) else {
                return;
            };
            let color = match kind {
                LineKind::Input => p.accent_ink,
                LineKind::Output => p.ink,
                LineKind::Error => p.error,
            };
            let at = view.row_rect(row).min + vec2(8.0 - view.x, 1.0);
            let job =
                LayoutJob::simple_singleline(text.replace('\t', "    "), theme::mono(), color);
            painter.galley(at, painter.layout_job(job), color);
        });
        if out.copy
            && let Some((_, text)) = self.list.selected.and_then(|row| self.lines.get(row))
        {
            ui.ctx().copy_text(text.clone());
        }
        submitted
    }

    fn input_line(
        &mut self,
        ui: &mut Ui,
        input: Id,
        prompt: &str,
        history: &History,
        busy: bool,
        assist: Option<&dyn LineAssist>,
    ) -> Option<String> {
        let mut submitted = None;
        ui.add_space(4.0);
        if let Some(assist) = assist {
            // The row is always there, so the console doesn't jump when it appears.
            let hint = assist.hint(&self.input).unwrap_or_default();
            ui.add(
                eframe::egui::Label::new(RichText::new(hint).font(theme::mono()).weak()).truncate(),
            );
        }
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(prompt)
                    .monospace()
                    .color(palette(ui).accent_ink),
            );
            let focused = ui.memory(|m| m.has_focus(input));
            let mut force = false;
            if focused && let Some(assist) = assist {
                force = self.popup_keys(ui, input, assist);
            }
            // After the list's keys: what changes when accepting isn't typing.
            let before = self.input.clone();
            if focused && self.popup.is_none() {
                self.history_keys(ui, input, history);
            }
            let edit = ui.add(
                TextEdit::singleline(&mut self.input)
                    .id(input)
                    .font(theme::mono())
                    .desired_width(ui.available_width() - 90.0),
            );
            if std::mem::take(&mut self.wants_focus) {
                edit.request_focus();
            }
            if let Some(assist) = assist {
                if self.input.is_empty() || !edit.has_focus() && !edit.lost_focus() {
                    self.popup = None;
                } else if force || self.input != before {
                    self.refresh(ui, input, assist, force);
                }
                self.popup_ui(ui, input, edit.rect);
            }
            if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                if !busy && !self.input.trim().is_empty() {
                    self.cursor.reset();
                    submitted = Some(std::mem::take(&mut self.input));
                }
                edit.request_focus();
            }
            if ui.button(tr(i18n::CLEAR)).clicked() {
                self.clear();
            }
        });
        ui.add_space(2.0);
        submitted
    }

    /// The list's keys and Ctrl+Space. Returns `true` if it must open even though nothing was
    /// typed.
    fn popup_keys(&mut self, ui: &Ui, input: Id, assist: &dyn LineAssist) -> bool {
        let explicit = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Space));
        let Some(popup) = self.popup.as_mut() else {
            return explicit;
        };
        let total = popup.items.len();
        let (down, up, tab, enter, close) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::Tab),
                popup.chosen && i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if down || up {
            popup.chosen = true;
            popup.selected = if down {
                (popup.selected + 1) % total
            } else {
                (popup.selected + total - 1) % total
            };
        }
        if close {
            self.popup = None;
        } else if tab || enter {
            let selected = popup.selected;
            self.accept(ui, input, selected);
            // After `CONFIG ` its subcommands come up.
            self.refresh(ui, input, assist, true);
            self.popup = self
                .popup
                .take()
                .filter(|p| p.replace.is_empty())
                .map(|p| Popup { chosen: false, ..p });
        }
        explicit
    }

    fn refresh(&mut self, ui: &Ui, input: Id, assist: &dyn LineAssist, explicit: bool) {
        let cursor = TextEdit::load_state(ui.ctx(), input)
            .and_then(|s| s.cursor.char_range())
            .map_or(self.input.len(), |r| {
                super::editor::byte_index(&self.input, r.primary.index.0)
            });
        let (replace, items) = assist.complete(&self.input, cursor);
        let word = self.input.get(replace.clone()).unwrap_or_default();
        // If it's already typed in full and it's the only one, the list would just get in the way.
        let done = items.len() == 1 && items[0].insert.trim().eq_ignore_ascii_case(word);
        self.popup =
            (!items.is_empty() && !done && (explicit || !word.is_empty())).then_some(Popup {
                replace,
                items,
                selected: 0,
                chosen: explicit,
            });
    }

    fn accept(&mut self, ui: &Ui, input: Id, chosen: usize) {
        let Some(popup) = self.popup.take() else {
            return;
        };
        let Some(item) = popup.items.get(chosen) else {
            return;
        };
        if popup.replace.end > self.input.len() || !self.input.is_char_boundary(popup.replace.start)
        {
            return;
        }
        self.input
            .replace_range(popup.replace.clone(), &item.insert);
        let at = popup.replace.start + item.insert.len();
        if let Some(mut state) = TextEdit::load_state(ui.ctx(), input) {
            let end = CCursor::new(self.input[..at].chars().count());
            state.cursor.set_char_range(Some(CCursorRange::one(end)));
            TextEdit::store_state(ui.ctx(), input, state);
        }
    }

    /// The list opens above the line, which is at the bottom of the window.
    fn popup_ui(&mut self, ui: &Ui, input: Id, edit: eframe::egui::Rect) {
        let Some(popup) = &self.popup else { return };
        let p = palette(ui);
        let rows: Vec<Row<'_>> = popup
            .items
            .iter()
            .map(|s| Row {
                label: s.insert.trim_end(),
                tag: s.tag,
                color: p.muted,
                detail: s.detail,
            })
            .collect();
        let pos = edit.left_top() - vec2(0.0, 4.0);
        let selected = popup.selected;
        let width = (edit.width()).clamp(320.0, 640.0);
        // While it's open, Tab accepts instead of moving to the next button.
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                input,
                eframe::egui::EventFilter {
                    tab: true,
                    ..Default::default()
                },
            );
        });
        let pivot = eframe::egui::Align2::LEFT_BOTTOM;
        if let Some(chosen) = suggest::popup_at(
            ui,
            input.with("suggest"),
            pos,
            pivot,
            &rows,
            selected,
            width,
        ) {
            self.accept(ui, input, chosen);
            self.wants_focus = true;
        }
    }

    fn history_keys(&mut self, ui: &Ui, input: Id, history: &History) {
        let (up, down) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
            )
        });
        let text = if up {
            self.cursor.older(history, &self.input)
        } else if down {
            self.cursor.newer(history)
        } else {
            None
        };
        let Some(text) = text else { return };
        self.input = text;
        // The cursor goes to the end, as in any terminal.
        if let Some(mut state) = TextEdit::load_state(ui.ctx(), input) {
            let end = CCursor::new(self.input.chars().count());
            state.cursor.set_char_range(Some(CCursorRange::one(end)));
            TextEdit::store_state(ui.ctx(), input, state);
        }
    }
}
