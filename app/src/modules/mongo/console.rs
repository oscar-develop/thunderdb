//! `runCommand` console: a JSON command against a database, with history and the
//! reply in the viewer. Dangerous commands ask for confirmation.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    Align, Frame, Id, Key, Layout, Margin, Modifiers, Panel, RichText, Role, ScrollArea, Spinner,
    Ui, WidgetInfo,
};
use thunderdb_core::UiError;
use thunderdb_core::history::History;
use thunderdb_core::value::ValueDoc;
use thunderdb_mongo::bson::Document;
use thunderdb_mongo::docs;
use thunderdb_mongo::safety;
use thunderdb_mongo::session::{MongoCmd, READ_ONLY};

use super::Link;
use crate::i18n::{self, tr};
use crate::theme::{self, palette};
use crate::widgets::choice::Choice;
use crate::widgets::confirm::Confirm;
use crate::widgets::controls;
use crate::widgets::editor::{CodeEditor, highlight_json};
use crate::widgets::icons;
use crate::widgets::value_view::ValueViewer;

pub struct ConsoleTab {
    pub id: u64,
    pub title: String,
    pub database: String,
    read_only: bool,
    editor: CodeEditor,
    running: Option<(u64, Instant)>,
    next_run: u64,
    reply: Option<(ValueViewer, Duration)>,
    error: Option<UiError>,
    pending: Option<(Confirm, Document)>,
    focus: bool,
}

impl ConsoleTab {
    pub fn new(id: u64, number: usize, database: String, read_only: bool) -> Self {
        Self {
            id,
            title: format!("{} {number}", tr(i18n::MG_CONSOLE)),
            database,
            read_only,
            editor: CodeEditor::new("{ \"ping\": 1 }".into(), highlight_json),
            running: None,
            next_run: 0,
            reply: None,
            error: None,
            pending: None,
            focus: true,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    pub fn reply(&mut self, run: u64, result: Result<(Arc<ValueDoc>, Duration), UiError>) {
        if self.running.is_none_or(|r| r.0 != run) {
            return;
        }
        self.running = None;
        match result {
            Ok((doc, elapsed)) => {
                let mut viewer = ValueViewer::default();
                viewer.set(doc);
                self.reply = Some((viewer, elapsed));
            }
            Err(e) => self.error = Some(e),
        }
    }

    pub fn stopped(&mut self, run: u64, error: UiError) {
        if self.running.is_some_and(|r| r.0 == run) {
            self.running = None;
            self.error = Some(error);
        }
    }

    #[cfg(test)]
    pub fn set_text(&mut self, text: &str) {
        self.editor.text = text.to_owned();
    }

    #[cfg(test)]
    pub fn has_reply(&self) -> bool {
        self.reply.is_some()
    }

    /// Sends the command, or asks for confirmation. Returns the text for the history.
    fn run(&mut self, link: &Link) -> Option<String> {
        let text = self.editor.text.trim().to_owned();
        let command = match docs::parse(&text) {
            Ok(c) if c.is_empty() => return None,
            Ok(c) => c,
            Err(e) => {
                self.error = Some(e);
                return None;
            }
        };
        // The logic checks it too; this way it warns without going to the server.
        if self.read_only && !safety::is_read_only(&command) {
            self.error = Some(UiError::new(READ_ONLY, ""));
            return None;
        }
        if let Some(danger) = safety::danger(&command) {
            let confirm = Confirm::new(
                tr(i18n::DANGER_TITLE),
                tr(danger.text()),
                tr(i18n::RUN_ANYWAY),
            )
            .code(docs::pretty(&command));
            // Dropping a whole database has to be typed.
            let confirm = if danger == safety::Danger::DropDatabase {
                confirm.type_to_confirm(self.database.clone())
            } else {
                confirm
            };
            self.pending = Some((confirm, command));
            return None;
        }
        self.send(link, command);
        Some(text)
    }

    fn send(&mut self, link: &Link, command: Document) {
        let run = self.next_run;
        self.next_run += 1;
        self.error = None;
        self.reply = None;
        self.running = Some((run, Instant::now()));
        link.send(MongoCmd::Command {
            tab: self.id,
            run,
            database: self.database.clone(),
            command,
        });
    }

    /// Returns the command that was run, for the history.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        link: &Link,
        databases: &[String],
        history: &History,
    ) -> Option<String> {
        let p = palette(ui);
        let margin = Margin::symmetric(10, 6);
        let mut run = false;
        let mut ran = None;
        Panel::top("mg-console-tools")
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let idle = self.running.is_none();
                    if ui
                        .add_enabled_ui(idle, |ui| {
                            controls::icon_text_button(ui, &icons::PLAY, tr(i18n::MG_RUN), true)
                        })
                        .inner
                        .on_hover_text("Ctrl+Intro")
                        .clicked()
                    {
                        run = true;
                    }
                    if self.running.is_some() && ui.button(tr(i18n::CANCEL)).clicked() {
                        link.send(MongoCmd::Cancel(self.id));
                    }
                    let current = databases.iter().position(|d| *d == self.database);
                    let (combo, picked) = Choice::new("mg-console-db", self.database.as_str())
                        .icon(&icons::DATABASE)
                        .width(180.0)
                        .show(ui, databases, current);
                    combo.on_hover_text(tr(i18n::DATABASE));
                    if let Some(database) = picked.and_then(|i| databases.get(i)) {
                        self.database.clone_from(database);
                    }
                    controls::menu_button(ui, tr(i18n::HISTORY), |ui| {
                        ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                            ui.set_max_width(520.0);
                            if history.is_empty() {
                                ui.weak(tr(i18n::NO_HISTORY));
                            }
                            for entry in history.iter().rev().take(200) {
                                let line = entry.text.replace('\n', " ");
                                let short: String = line.chars().take(90).collect();
                                if ui.button(short).clicked() {
                                    self.editor.text.clone_from(&entry.text);
                                    ui.close();
                                }
                            }
                        });
                    });
                    if self.read_only {
                        controls::pill(ui, tr(i18n::READ_ONLY), p.accent_ink);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some((_, since)) = self.running {
                            ui.weak(format!("{:.1} s", since.elapsed().as_secs_f32()));
                            ui.add(Spinner::new().size(14.0));
                            ui.ctx().request_repaint_after(Duration::from_millis(100));
                        } else if let Some((_, elapsed)) = &self.reply {
                            ui.weak(super::elapsed(*elapsed));
                        }
                    });
                });
                let id = Id::unique(("mg-console-editor", self.id));
                ScrollArea::vertical()
                    .max_height(200.0)
                    .id_salt(("mg-console-scroll", self.id))
                    .show(ui, |ui| {
                        if std::mem::take(&mut self.focus) {
                            ui.memory_mut(|m| m.request_focus(id));
                        }
                        let out = self.editor.show(ui, id);
                        out.response.widget_info(|| {
                            WidgetInfo::labeled(Role::MultilineTextInput, true, &self.title)
                        });
                        if out.response.has_focus() {
                            run |= ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
                        }
                    });
                ui.weak(tr(i18n::MG_CONSOLE_HINT));
            });
        if run && self.running.is_none() {
            ran = self.run(link);
        }
        if let Some((confirm, command)) = &mut self.pending {
            match confirm.show(ui.ctx()) {
                Some(true) => {
                    let command = command.clone();
                    self.pending = None;
                    ran = Some(self.editor.text.trim().to_owned());
                    self.send(link, command);
                }
                Some(false) => self.pending = None,
                None => {}
            }
        }
        if let Some(error) = &self.error {
            Frame::new().inner_margin(Margin::same(12)).show(ui, |ui| {
                ui.label(
                    RichText::new(tr(error.title))
                        .font(crate::theme::semibold(13.5))
                        .color(p.error),
                );
                ui.label(RichText::new(&error.detail).font(theme::mono()));
            });
            return ran;
        }
        match &mut self.reply {
            Some((viewer, _)) => viewer.show(ui, Id::unique(("mg-console-reply", self.id))),
            None if self.running.is_some() => {
                ui.centered_and_justified(|ui| ui.add(Spinner::new()));
            }
            None => {}
        }
        ran
    }
}
