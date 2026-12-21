//! Main window: sidebar, connection tabs and common dialogs.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, CentralPanel, Color32, Context, Frame, Key, Layout, Margin, Modifiers, Panel,
    Rect, RichText, Role, ScrollArea, Sense, TextureHandle, Ui, WidgetInfo, pos2, vec2,
};
use thunderdb_core::link::{Poll, RequestId, Waker};
use thunderdb_core::module::Icon;
use thunderdb_core::secrets::{Secret, SecretStore};
use thunderdb_core::settings::Settings;
use thunderdb_core::storage::{Storage, StorageCmd, StorageEvt};
use thunderdb_core::{Lang, Profile, ProfileId, UiError};

use crate::i18n::{self, tr};
use crate::modules::gallery::Scene;
use crate::perf::Perf;
use crate::preferences::{Preferences, Section};
use crate::registry::{self, AppCx, ConnStatus, ConnectionView, ModuleUi, Probe};
use crate::theme::{self, Palette, dialog, palette};
use crate::update::{self, Checked, Release};
use crate::widgets::confirm::Confirm;
use crate::widgets::form::{FormAction, ProfileForm};
use crate::widgets::icons::{self, icon_button};
use crate::widgets::list::paint_line;
use crate::widgets::notices::Notices;
use crate::widgets::tabs::{Tab, TabEvent, move_tab, tabs};
use tokio::sync::oneshot::error::TryRecvError;

/// Maximum time per frame for reading events; the rest is left for drawing.
const POLL_BUDGET: Duration = Duration::from_millis(4);

struct Connection {
    profile: Profile,
    module: usize,
    view: Box<dyn ConnectionView>,
}

enum Question {
    DeleteProfile(ProfileId),
    CloseTab(ProfileId),
    Quit,
}

/// Connection test of the open form.
enum Testing {
    /// The already saved secrets are missing and must be requested from the keyring.
    Secrets {
        request: RequestId,
        profile: Profile,
        typed: BTreeMap<String, Option<Secret>>,
    },
    Running(Probe),
}

pub struct Shell {
    // Order matters: connections are dropped before the runtime that runs them.
    tabs: Vec<Connection>,
    active_tab: usize,
    storage: Option<Storage>,
    cx: AppCx,
    _runtime: Option<tokio::runtime::Runtime>,

    modules: Vec<Box<dyn ModuleUi>>,
    /// The kind of connection chosen in the sidebar; `None` shows them all.
    active_module: Option<usize>,
    /// "New connection" from "All": first asks which kind.
    choosing_module: bool,
    /// The list of keyboard shortcuts is open.
    shortcuts_open: bool,
    /// `None` until the disk is read.
    profiles: Option<Vec<Profile>>,
    settings: Settings,
    /// The settings window, with the version and the updates.
    prefs: Preferences,
    /// Changed in the settings window and not written yet.
    settings_unsaved: bool,
    /// Connections waiting for their secrets from the keyring.
    opening: HashMap<RequestId, ProfileId>,
    form: Option<ProfileForm>,
    testing: Option<Testing>,
    confirm: Option<(Question, Confirm)>,
    quitting: bool,
    notices: Notices,
    logo: Option<TextureHandle>,
    pub perf: Perf,
    /// Whether new versions are checked when the settings load (not in tests or screenshots).
    pub check_updates: bool,
    update_check: Option<tokio::sync::oneshot::Receiver<Checked>>,
    /// New version to announce.
    update: Option<Release>,
}

impl Shell {
    pub fn new(
        ctx: &Context,
        config_dir: PathBuf,
        secrets: Arc<dyn SecretStore>,
        gallery: Option<Scene>,
    ) -> anyhow::Result<Self> {
        theme::install(ctx);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .thread_name("worker")
            .enable_all()
            .build()?;
        let waker: Waker = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        let storage = Storage::start(config_dir, secrets, Arc::clone(&waker))?;
        storage.link.send(StorageCmd::Load {
            first_lang: system_lang(),
        });
        let settings = Settings::default();
        theme::apply(ctx, settings.theme, settings.zoom_percent);
        Ok(Self {
            tabs: Vec::new(),
            active_tab: 0,
            storage: Some(storage),
            cx: AppCx {
                runtime: runtime.handle().clone(),
                waker,
            },
            _runtime: Some(runtime),
            modules: registry::modules(gallery),
            active_module: None,
            choosing_module: false,
            shortcuts_open: false,
            profiles: None,
            settings,
            prefs: Preferences::default(),
            settings_unsaved: false,
            opening: HashMap::new(),
            form: None,
            testing: None,
            confirm: None,
            quitting: false,
            notices: Notices::default(),
            logo: load_logo(ctx),
            perf: Perf::default(),
            check_updates: false,
            update_check: None,
            update: None,
        })
    }

    /// Waits for pending writes before quitting.
    pub fn shutdown(&mut self) {
        self.testing = None;
        self.save_histories();
        self.tabs.clear();
        if let Some(storage) = self.storage.take() {
            storage.shutdown(Duration::from_secs(3));
        }
        if let Some(runtime) = self._runtime.take() {
            runtime.shutdown_timeout(Duration::from_secs(1));
        }
        if let Some((installer, all_users)) = self.prefs.installer()
            && let Err(e) = update::run_installer(installer, all_users)
        {
            log::error!("could not run the installer {}: {e}", installer.display());
        }
    }

    fn send(&self, cmd: StorageCmd) -> Option<RequestId> {
        self.storage.as_ref().map(|s| s.link.send(cmd))
    }

    /// Reads pending events. Also called with the window hidden.
    pub fn logic(&mut self, ctx: &Context) {
        let start = Instant::now();
        let mut events = Vec::new();
        let mut more = false;
        if let Some(storage) = &mut self.storage {
            match storage
                .link
                .poll(POLL_BUDGET, |e| events.push((e.id, e.body)))
            {
                Poll::Idle => {}
                Poll::More => more = true,
                Poll::Closed => {
                    self.storage = None;
                    self.notices.error(UiError::new(i18n::LOAD_THREAD_DIED, ""));
                }
            }
        }
        for (id, event) in events {
            self.storage_event(ctx, id, event);
        }
        // The visible tab goes first; the others share what's left.
        let count = self.tabs.len();
        for i in 0..count {
            let i = (self.active_tab + i) % count;
            let left = POLL_BUDGET.saturating_sub(start.elapsed());
            more |= self.tabs[i].view.poll(left);
        }
        if more {
            ctx.request_repaint();
        }
        self.save_histories();
        self.poll_test();
        self.poll_update();
        if self.prefs.poll() {
            // The new version is downloaded: closing ThunderDB installs it.
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        }
        self.close_requested(ctx);
    }

    fn save_histories(&mut self) {
        for tab in &mut self.tabs {
            if let Some(history) = tab.view.take_history()
                && let Some(storage) = &self.storage
            {
                let cmd = StorageCmd::SaveHistory(tab.profile.id, history);
                storage.link.send(cmd);
            }
            if let Some(layout) = tab.view.take_layout()
                && let Some(storage) = &self.storage
            {
                storage
                    .link
                    .send(StorageCmd::SaveLayout(tab.profile.id, layout));
            }
        }
    }

    fn test(&mut self, profile: Profile, typed: BTreeMap<String, Option<Secret>>) {
        let needs_saved = profile.secrets.iter().any(|key| !typed.contains_key(key));
        if needs_saved && let Some(request) = self.send(StorageCmd::LoadSecrets(profile.id)) {
            self.testing = Some(Testing::Secrets {
                request,
                profile,
                typed,
            });
        } else {
            self.probe(&profile, HashMap::new(), typed);
        }
        if let Some(form) = &mut self.form {
            form.start_test();
        }
    }

    fn probe(
        &mut self,
        profile: &Profile,
        mut secrets: HashMap<String, Secret>,
        typed: BTreeMap<String, Option<Secret>>,
    ) {
        for (key, value) in typed {
            match value {
                Some(secret) => secrets.insert(key, secret),
                None => secrets.remove(&key),
            };
        }
        self.testing = self
            .module_of(profile)
            .map(|m| Testing::Running(self.modules[m].probe(profile, secrets, &self.cx)));
    }

    fn poll_test(&mut self) {
        let Some(Testing::Running(probe)) = &mut self.testing else {
            return;
        };
        let result = match probe.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Closed) => Err(UiError::new(i18n::SESSION_DIED, "")),
        };
        self.testing = None;
        if let Some(form) = &mut self.form {
            form.finish_test(result);
        }
    }

    fn poll_update(&mut self) {
        let Some(check) = &mut self.update_check else {
            return;
        };
        match check.try_recv() {
            Ok(found) => {
                self.update_check = None;
                // At startup a failed check isn't worth a word; the settings window tells it.
                self.update = found
                    .ok()
                    .flatten()
                    .filter(|r| r.version != self.settings.skipped_version);
                if let Some(release) = &self.update {
                    self.prefs.found(release.clone());
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Closed) => self.update_check = None,
        }
    }

    fn update_dialog(&mut self, ctx: &Context) {
        let Some(release) = &self.update else {
            return;
        };
        let mut close = false;
        let mut skip = false;
        let mut install = false;
        let can_install = self.prefs.can_install();
        let modal = dialog(ctx, "update").show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(tr(i18n::UPDATE_TITLE));
            ui.add_space(6.0);
            ui.label(RichText::new(format!("ThunderDB {}", release.version)).strong());
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    tr(i18n::UPDATE_YOU_HAVE),
                    update::current()
                ))
                .color(palette(ui).muted),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if can_install {
                    if ui
                        .add(theme::primary_button(ui, tr(i18n::UPDATE_NOW)))
                        .clicked()
                    {
                        install = true;
                    }
                } else if ui.button(tr(i18n::UPDATE_DOWNLOAD)).clicked() {
                    ui.ctx()
                        .open_url(egui::OpenUrl::new_tab(update::DOWNLOAD_PAGE));
                    close = true;
                }
                if !release.notes_url.is_empty() && ui.button(tr(i18n::UPDATE_NOTES)).clicked() {
                    ui.ctx()
                        .open_url(egui::OpenUrl::new_tab(&release.notes_url));
                }
                if ui.button(tr(i18n::UPDATE_LATER)).clicked() {
                    close = true;
                }
                if ui.button(tr(i18n::UPDATE_SKIP)).clicked() {
                    skip = true;
                }
            });
        });
        if install && let Some(release) = self.update.take() {
            self.prefs.show_section(Section::About);
            self.prefs.install(&self.cx, release);
        } else if skip && let Some(release) = self.update.take() {
            self.settings.skipped_version = release.version;
            self.send(StorageCmd::SaveSettings(self.settings.clone()));
        } else if close || modal.should_close() {
            self.update = None;
        }
    }

    fn storage_event(&mut self, ctx: &Context, id: RequestId, event: StorageEvt) {
        match event {
            StorageEvt::Loaded { settings, profiles } => {
                i18n::set_lang(settings.lang);
                theme::apply(ctx, settings.theme, settings.zoom_percent);
                if self.check_updates && settings.check_updates {
                    self.update_check =
                        Some(update::check(&self.cx.runtime, Arc::clone(&self.cx.waker)));
                }
                self.settings = settings;
                self.profiles = Some(profiles);
            }
            StorageEvt::ProfileSaved(profile) => {
                let profiles = self.profiles.get_or_insert_default();
                match profiles.iter_mut().find(|p| p.id == profile.id) {
                    Some(existing) => *existing = profile,
                    None => profiles.push(profile),
                }
            }
            StorageEvt::ProfileDeleted(id) => {
                if let Some(profiles) = &mut self.profiles {
                    profiles.retain(|p| p.id != id);
                }
                self.close_tab(id);
            }
            StorageEvt::Secrets(profile, secrets) => {
                if matches!(&self.testing, Some(Testing::Secrets { request, .. }) if *request == id)
                {
                    if let Some(Testing::Secrets { profile, typed, .. }) = self.testing.take() {
                        self.probe(&profile, secrets, typed);
                    }
                } else if self.opening.remove(&id).is_some()
                    && let Some(profile) = self.profile(profile)
                {
                    self.open_tab(profile, secrets);
                }
            }
            StorageEvt::History(profile, history) => {
                let limit = self.settings.history_limit;
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.profile.id == profile) {
                    tab.view.set_history(history, limit);
                }
            }
            StorageEvt::Layout(profile, layout) => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.profile.id == profile) {
                    tab.view.set_layout(layout);
                }
            }
            StorageEvt::Failed(error) => {
                self.opening.remove(&id);
                if matches!(&self.testing, Some(Testing::Secrets { request, .. }) if *request == id)
                {
                    self.testing = None;
                    if let Some(form) = &mut self.form {
                        form.finish_test(Err(error));
                    }
                } else {
                    self.notices.error(error);
                }
            }
        }
    }

    fn profile(&self, id: ProfileId) -> Option<Profile> {
        self.profiles.iter().flatten().find(|p| p.id == id).cloned()
    }

    fn module_of(&self, profile: &Profile) -> Option<usize> {
        self.modules
            .iter()
            .position(|m| m.module().id() == profile.module)
    }

    fn open(&mut self, profile: &Profile) {
        self.prefs.open = false;
        if let Some(i) = self.tabs.iter().position(|t| t.profile.id == profile.id) {
            self.active_tab = i;
        } else if profile.secrets.is_empty() {
            self.open_tab(profile.clone(), HashMap::new());
        } else if !self.opening.values().any(|id| *id == profile.id)
            && let Some(request) = self.send(StorageCmd::LoadSecrets(profile.id))
        {
            self.opening.insert(request, profile.id);
        }
    }

    fn open_tab(&mut self, mut profile: Profile, secrets: HashMap<String, Secret>) {
        let Some(module) = self.module_of(&profile) else {
            return;
        };
        let ui = &self.modules[module];
        // An old profile may lack the fields added later.
        ui.module().profile_schema().normalize(&mut profile.config);
        let view = ui.open(&profile, secrets, &self.cx);
        self.send(StorageCmd::LoadHistory(profile.id));
        self.send(StorageCmd::LoadLayout(profile.id));
        self.tabs.push(Connection {
            profile,
            module,
            view,
        });
        self.active_tab = self.tabs.len() - 1;
    }

    /// Opens the components gallery without saving any profile.
    pub fn open_gallery(&mut self) {
        let Some(i) = self
            .modules
            .iter()
            .position(|m| m.module().id() == crate::modules::gallery::ID)
        else {
            return;
        };
        self.active_module = Some(i);
        let mut profile = Profile::new(self.modules[i].module());
        profile.name = "Gallery".into();
        self.open_tab(profile, HashMap::new());
    }

    fn close_tab(&mut self, id: ProfileId) {
        let Some(i) = self.tabs.iter().position(|t| t.profile.id == id) else {
            return;
        };
        self.save_histories();
        self.tabs.remove(i);
        if i < self.active_tab {
            self.active_tab -= 1;
        }
        self.active_tab = self.active_tab.min(self.tabs.len().saturating_sub(1));
    }

    fn ask_close_tab(&mut self, index: usize) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let id = tab.profile.id;
        match tab.view.close_guard() {
            Some(reason) => self.ask_pending(Question::CloseTab(id), reason),
            None => self.close_tab(id),
        }
    }

    fn ask_pending(&mut self, question: Question, reason: String) {
        let confirm = Confirm::new(tr(i18n::PENDING_CLOSE), reason, tr(i18n::CLOSE_ANYWAY));
        self.confirm = Some((question, confirm));
    }

    fn close_requested(&mut self, ctx: &Context) {
        if self.quitting || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let reasons: Vec<String> = self
            .tabs
            .iter()
            .filter_map(|t| Some(format!("{}: {}", t.profile.name, t.view.close_guard()?)))
            .collect();
        if !reasons.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ask_pending(Question::Quit, reasons.join("\n"));
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.shortcuts(&ctx);
        self.status_bar(ui);
        self.sidebar(ui);
        CentralPanel::no_frame().show(ui, |ui| {
            ui.painter().rect_filled(ui.max_rect(), 0.0, palette(ui).bg);
            self.content(ui);
        });
        self.dialogs(&ctx);
        self.notices.show(&ctx);
        self.perf.show(&ctx);
    }

    fn shortcuts(&mut self, ctx: &Context) {
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma)) {
            self.prefs.show_section(Section::General);
        }
        if self.prefs.open && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.prefs.open = false;
        }
        if ctx.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::F1) || i.consume_key(Modifiers::COMMAND, Key::Slash)
        }) {
            self.shortcuts_open = !self.shortcuts_open;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F12)) {
            self.perf.visible = !self.perf.visible;
            self.perf.continuous = false;
        }
        let modal_open = self.form.is_some()
            || self.confirm.is_some()
            || self.update.is_some()
            || self.choosing_module
            || self.shortcuts_open;
        if modal_open || self.tabs.is_empty() {
            return;
        }
        let (close, back, next) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::W),
                i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab),
                i.consume_key(Modifiers::CTRL, Key::Tab),
            )
        });
        let count = self.tabs.len();
        if close {
            self.ask_close_tab(self.active_tab);
        } else if back {
            self.active_tab = (self.active_tab + count - 1) % count;
        } else if next {
            self.active_tab = (self.active_tab + 1) % count;
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let fill = palette(ui).panel;
        Panel::left("sidebar")
            .default_size(240.0)
            .size_range(190.0..=420.0)
            .frame(Frame::new().fill(fill).inner_margin(Margin::same(10)))
            .show(ui, |ui| {
                // The logo and the name go back home, out of the settings.
                let name = RichText::new("ThunderDB").size(16.0).strong();
                let button = match &self.logo {
                    Some(logo) => {
                        egui::Button::new((egui::Image::new((logo.id(), vec2(26.0, 26.0))), name))
                    }
                    None => egui::Button::new(name),
                };
                let home = ui.add(button.frame(false));
                if home
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    self.prefs.open = false;
                }
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                let all = tr(i18n::ALL_CONNECTIONS);
                if nav_row(ui, &icons::ALL, all, self.active_module.is_none()) {
                    self.active_module = None;
                    self.prefs.open = false;
                }
                for (i, module) in self.modules.iter().enumerate() {
                    let m = module.module();
                    if nav_row(ui, &m.icon(), m.name(), self.active_module == Some(i)) {
                        self.active_module = Some(i);
                        self.prefs.open = false;
                    }
                }
                ui.add_space(14.0);
                self.profile_list(ui);
            });
    }

    /// The thin bar at the bottom: settings and GitHub on the left, the version on the right.
    fn status_bar(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        Panel::bottom("status-bar")
            .exact_size(28.0)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(p.panel)
                    .inner_margin(Margin::symmetric(6, 2)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if icon_button(ui, &icons::SLIDERS, tr(i18n::SETTINGS)).clicked() {
                        self.prefs.show_section(Section::General);
                    }
                    if icon_button(ui, &icons::GITHUB, tr(i18n::OPEN_GITHUB)).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(update::REPO_URL));
                    }
                    if icon_button(ui, &icons::KEYBOARD, tr(i18n::SHORTCUTS)).clicked() {
                        self.shortcuts_open = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let version = ui
                            .add(
                                egui::Label::new(
                                    RichText::new(format!("v{}", update::current()))
                                        .small()
                                        .color(p.muted),
                                )
                                .sense(Sense::click()),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(tr(i18n::VERSION_HELP));
                        if version.clicked() {
                            self.prefs.show_section(Section::About);
                            // Not in tests, screenshots or the gallery: no requests to the internet.
                            if self.check_updates {
                                self.prefs.check(&self.cx);
                            }
                        }
                        if let Some(release) = self.prefs.available() {
                            let text = format!("{} {}", tr(i18n::NEW_VERSION), release.version);
                            let link = ui.add(
                                egui::Label::new(RichText::new(text).small().color(p.accent))
                                    .sense(Sense::click()),
                            );
                            if link
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.prefs.show_section(Section::About);
                            }
                        }
                    });
                });
            });
    }

    fn profile_list(&mut self, ui: &mut Ui) {
        let filter = self.active_module.map(|m| self.modules[m].module().id());
        let mut create = false;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tr(i18n::CONNECTIONS))
                    .small()
                    .color(palette(ui).muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(self.profiles.is_some(), |ui| {
                    create = icon_button(ui, &icons::PLUS, tr(i18n::NEW_CONNECTION)).clicked();
                });
            });
        });
        if create {
            match self.active_module {
                Some(m) => self.form = Some(ProfileForm::create(self.modules[m].module())),
                None => self.choosing_module = true,
            }
        }
        let Some(profiles) = &self.profiles else {
            ui.weak(tr(i18n::LOADING));
            return;
        };
        let shown = |favorite: bool| -> Vec<&Profile> {
            profiles
                .iter()
                .filter(|p| {
                    p.favorite == favorite && filter.as_ref().is_none_or(|id| p.module == *id)
                })
                .collect()
        };
        let (favorites, others) = (shown(true), shown(false));
        let mut action = None;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if favorites.is_empty() && others.is_empty() {
                ui.add_space(4.0);
                ui.weak(tr(i18n::NO_CONNECTIONS));
                return;
            }
            let groups = [
                (i18n::FAVORITE_CONNECTIONS, &favorites),
                (i18n::OTHER_CONNECTIONS, &others),
            ];
            for (title, group) in groups {
                if group.is_empty() {
                    continue;
                }
                // Without favorites there is a single list and it needs no title.
                if !favorites.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new(tr(title)).small().color(palette(ui).muted));
                }
                if let Some(a) = self.group(ui, group, filter.is_none()) {
                    action = Some(a);
                }
            }
        });
        match action {
            Some(ListAction::Row(RowAction::Open, profile)) => self.open(&profile),
            Some(ListAction::Row(RowAction::Edit, profile)) => {
                if let Some(m) = self.module_of(&profile) {
                    self.form = Some(ProfileForm::edit(profile, self.modules[m].module()));
                }
            }
            Some(ListAction::Row(RowAction::Favorite, mut profile)) => {
                profile.favorite = !profile.favorite;
                // Moves at once; the storage confirms it with `ProfileSaved`.
                if let Some(shown) = self
                    .profiles
                    .iter_mut()
                    .flatten()
                    .find(|p| p.id == profile.id)
                {
                    shown.favorite = profile.favorite;
                }
                self.send(StorageCmd::SaveProfile {
                    profile,
                    secrets: BTreeMap::new(),
                });
            }
            Some(ListAction::Row(RowAction::Delete, profile)) => {
                let confirm = Confirm::new(
                    tr(i18n::DELETE_PROFILE),
                    format!("{}\n\n{}", profile.name, tr(i18n::DELETE_PROFILE_BODY)),
                    tr(i18n::DELETE),
                );
                self.confirm = Some((Question::DeleteProfile(profile.id), confirm));
            }
            Some(ListAction::Move { id, target, after }) => {
                if let Some(profiles) = &mut self.profiles
                    && move_profile(profiles, id, target, after)
                {
                    let order = profiles.iter().map(|p| p.id).collect();
                    self.send(StorageCmd::ReorderProfiles(order));
                }
            }
            None => {}
        }
    }

    /// One group of the sidebar. Its rows are reordered by dragging them, within the group.
    fn group(&self, ui: &mut Ui, group: &[&Profile], show_kind: bool) -> Option<ListAction> {
        let p = palette(ui);
        let mut action = None;
        let mut rects = Vec::with_capacity(group.len());
        let (mut dragging, mut dropped) = (None, None);
        for (i, profile) in group.iter().enumerate() {
            let module = self.module_of(profile).map(|m| self.modules[m].module());
            let tab = self.tabs.iter().find(|t| t.profile.id == profile.id);
            let dot = tab.and_then(|t| status_color(t.view.status(), p));
            let summary = module.map(|m| m.summary(profile)).unwrap_or_default();
            let kind = module.filter(|_| show_kind).map(|m| m.icon());
            let (response, row) = profile_row(ui, profile, &summary, kind.as_ref(), dot);
            rects.push(response.rect);
            if response.dragged() {
                dragging = Some(i);
            }
            if response.drag_stopped() {
                dropped = Some(i);
            }
            if let Some(row) = row {
                action = Some(ListAction::Row(row, (*profile).clone()));
            }
        }
        let pointer = ui.input(|i| i.pointer.latest_pos());
        if let (Some(from), Some(pointer)) = (dragging.or(dropped), pointer) {
            // The gap the pointer is over: 0 is before the first row.
            let slot = rects.iter().filter(|r| r.center().y < pointer.y).count();
            let moves = slot != from && slot != from + 1;
            if dragging.is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                if moves {
                    let y = match slot {
                        0 => rects[0].top() - 1.0,
                        n => rects[n - 1].bottom() + 1.0,
                    };
                    let line = egui::Stroke::new(2.0, p.accent);
                    ui.painter().hline(rects[from].x_range(), y, line);
                }
            } else if moves {
                let (target, after) = match slot {
                    0 => (group[0].id, false),
                    n => (group[n - 1].id, true),
                };
                action = Some(ListAction::Move {
                    id: group[from].id,
                    target,
                    after,
                });
            }
        }
        action
    }

    /// "New connection" from "All": which kind it is.
    fn module_picker(&mut self, ctx: &Context) {
        if !self.choosing_module {
            return;
        }
        let mut chosen = None;
        let mut cancel = false;
        let modal = dialog(ctx, "module-picker").show(ctx, |ui| {
            ui.set_width(280.0);
            ui.heading(tr(i18n::CONNECTION_TYPE));
            ui.add_space(10.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, module) in self.modules.iter().enumerate() {
                let m = module.module();
                if m.id() != crate::modules::gallery::ID && nav_row(ui, &m.icon(), m.name(), false)
                {
                    chosen = Some(i);
                }
            }
            ui.add_space(12.0);
            cancel = ui.button(tr(i18n::CANCEL)).clicked();
        });
        if let Some(i) = chosen {
            self.choosing_module = false;
            self.form = Some(ProfileForm::create(self.modules[i].module()));
        } else if cancel || modal.should_close() {
            self.choosing_module = false;
        }
    }

    fn content(&mut self, ui: &mut Ui) {
        let settings = self.prefs.open;
        if self.tabs.is_empty() && !settings {
            self.welcome(ui);
            return;
        }
        let p = palette(ui);
        // The settings go after the connections while they are open.
        let count = self.tabs.len();
        let mut items: Vec<Tab<'_>> = self
            .tabs
            .iter()
            .map(|t| Tab {
                icon: Some(self.modules[t.module].module().icon()),
                dot: status_color(t.view.status(), p),
                ..Tab::new(&t.profile.name)
            })
            .collect();
        if settings {
            items.push(Tab {
                icon: Some(icons::SLIDERS),
                ..Tab::new(tr(i18n::SETTINGS))
            });
        }
        let active = if settings { count } else { self.active_tab };
        let event = tabs(ui, "connections", &items, active);
        if settings {
            self.preferences(ui);
        } else if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            ui.push_id(tab.profile.id, |ui| tab.view.ui(ui));
        }
        match event {
            Some(TabEvent::Select(i)) if i < count => {
                self.prefs.open = false;
                self.active_tab = i;
            }
            Some(TabEvent::Close(i)) if i < count => self.ask_close_tab(i),
            Some(TabEvent::Close(_)) => self.prefs.open = false,
            Some(TabEvent::Move { from, to }) if from < count && to < count => {
                move_tab(&mut self.tabs, &mut self.active_tab, from, to);
            }
            _ => {}
        }
    }

    fn welcome(&self, ui: &mut Ui) {
        let top = (ui.available_height() * 0.5 - 110.0).max(20.0);
        ui.vertical_centered(|ui| {
            ui.add_space(top);
            if let Some(logo) = &self.logo {
                ui.image((logo.id(), vec2(112.0, 112.0)));
            }
            ui.add_space(14.0);
            ui.heading("ThunderDB");
            ui.weak(tr(i18n::EMPTY_BODY));
        });
    }

    fn shortcuts_dialog(&mut self, ctx: &Context) {
        let mut close = false;
        let modal = dialog(ctx, "shortcuts").show(ctx, |ui| {
            ui.set_width(500.0);
            ui.heading(tr(i18n::SHORTCUTS));
            ui.add_space(8.0);
            egui::Grid::new("shortcut-grid")
                .num_columns(2)
                .spacing([24.0, 6.0])
                .striped(true)
                .show(ui, |ui| {
                    for (keys, what) in SHORTCUTS {
                        ui.label(RichText::new(*keys).monospace());
                        ui.label(tr(*what));
                        ui.end_row();
                    }
                });
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(tr(i18n::CLOSE)).clicked() {
                    close = true;
                }
            });
        });
        if close || modal.should_close() {
            self.shortcuts_open = false;
        }
    }

    fn dialogs(&mut self, ctx: &Context) {
        self.module_picker(ctx);
        if let Some(action) = self.form.as_mut().and_then(|f| f.show(ctx)) {
            self.testing = None;
            match action {
                FormAction::Test { profile, secrets } => self.test(profile, secrets),
                FormAction::Save { profile, secrets } => {
                    self.form = None;
                    self.send(StorageCmd::SaveProfile { profile, secrets });
                }
                FormAction::Cancel => self.form = None,
            }
        }
        if let Some((_, confirm)) = &mut self.confirm
            && let Some(accepted) = confirm.show(ctx)
            && let Some((question, _)) = self.confirm.take()
            && accepted
        {
            match question {
                Question::DeleteProfile(id) => {
                    self.send(StorageCmd::DeleteProfile(id));
                }
                Question::CloseTab(id) => self.close_tab(id),
                Question::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        if self.shortcuts_open {
            self.shortcuts_dialog(ctx);
        }
        if self.form.is_none() && self.confirm.is_none() {
            self.update_dialog(ctx);
        }
    }

    fn preferences(&mut self, ui: &mut Ui) {
        let ctx = &ui.ctx().clone();
        let before = self.settings.clone();
        let mut close_app = false;
        self.prefs.page(
            ui,
            &mut self.settings,
            self.logo.as_ref(),
            &self.cx,
            &mut close_app,
        );
        if close_app {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        }
        if self.settings != before {
            i18n::set_lang(self.settings.lang);
            if self.settings.theme != before.theme {
                theme::apply(ctx, self.settings.theme, self.settings.zoom_percent);
            }
            self.settings_unsaved = true;
        }
        // Saved once the mouse is let go: the zoom slider changes on every step of a drag.
        if self.settings_unsaved && !ctx.input(|i| i.pointer.any_down()) {
            self.settings_unsaved = false;
            self.send(StorageCmd::SaveSettings(self.settings.clone()));
        }
    }
}

fn status_color(status: ConnStatus, p: &Palette) -> Option<Color32> {
    match status {
        ConnStatus::Idle => None,
        ConnStatus::Busy => Some(p.accent),
        ConnStatus::Connected => Some(p.ok),
    }
}

/// System language for the first launch. In tests, always Spanish.
fn system_lang() -> Lang {
    if cfg!(test) {
        return Lang::Es;
    }
    Lang::from_locale(&sys_locale::get_locale().unwrap_or_default())
}

fn load_logo(ctx: &Context) -> Option<TextureHandle> {
    let icon = crate::app_icon()?;
    let size = [icon.width as usize, icon.height as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
    let options = egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
    Some(ctx.load_texture("logo", image, options))
}

/// A row of the sidebar's navigation (and of the kind picker).
fn nav_row(ui: &mut Ui, icon: &Icon, name: &str, selected: bool) -> bool {
    let p = palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, name));
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 6.0, p.hover);
    } else if response.hovered() || response.has_focus() {
        painter.rect_filled(rect, 6.0, p.raised);
    }
    let color = if selected { p.accent_ink } else { p.muted };
    let at = Rect::from_min_size(
        pos2(rect.left() + 9.0, rect.center().y - 9.0),
        vec2(18.0, 18.0),
    );
    icons::paint(painter, at, icon, color);
    let text = rect.with_min_x(rect.left() + 36.0);
    paint_line(painter, text, name, theme::body(), p.ink, false);
    response.clicked()
}

#[derive(Clone, Copy)]
enum RowAction {
    Open,
    Edit,
    Favorite,
    Delete,
}

enum ListAction {
    Row(RowAction, Profile),
    /// Dragged next to `target`: before it, or after it if `after`.
    Move {
        id: ProfileId,
        target: ProfileId,
        after: bool,
    },
}

/// Puts `id` before or after `target`. Says whether anything changed.
fn move_profile(
    profiles: &mut Vec<Profile>,
    id: ProfileId,
    target: ProfileId,
    after: bool,
) -> bool {
    if id == target {
        return false;
    }
    let Some(from) = profiles.iter().position(|p| p.id == id) else {
        return false;
    };
    let profile = profiles.remove(from);
    let Some(to) = profiles.iter().position(|p| p.id == target) else {
        profiles.insert(from, profile);
        return false;
    };
    profiles.insert(to + usize::from(after), profile);
    true
}

/// `kind` is the icon of the connection's kind, shown when every kind is listed together.
fn profile_row(
    ui: &mut Ui,
    profile: &Profile,
    summary: &str,
    kind: Option<&Icon>,
    dot: Option<Color32>,
) -> (egui::Response, Option<RowAction>) {
    let p = palette(ui);
    let mut action = None;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
    // Its own id: the hover buttons of another row change the automatic ones, and a drag
    // would be lost halfway.
    let id = ui.scope_id().with(("profile-row", profile.id));
    let response = ui.interact(rect, id, Sense::click_and_drag());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &profile.name));
    let hovered = response.contains_pointer();
    if response.dragged() {
        ui.painter().rect_filled(rect, 6.0, p.hover);
    } else if hovered || response.has_focus() {
        ui.painter().rect_filled(rect, 6.0, p.raised);
    }
    let mut text = rect.shrink2(vec2(9.0, 4.0));
    if let Some(icon) = kind {
        let at = Rect::from_min_size(pos2(text.left(), rect.center().y - 8.0), vec2(16.0, 16.0));
        icons::paint(ui.painter(), at, icon, p.muted);
        text.min.x += 24.0;
    }
    if hovered {
        text.max.x -= 80.0;
    }
    let (top, bottom) = text.split_top_bottom_at_fraction(0.55);
    let width = paint_line(
        ui.painter(),
        top,
        &profile.name,
        theme::body(),
        p.ink,
        false,
    );
    paint_line(
        ui.painter(),
        bottom,
        summary,
        theme::small(),
        p.muted,
        false,
    );
    if let Some(color) = dot {
        let at = pos2(top.left() + width + 10.0, top.center().y);
        ui.painter().circle_filled(at, 3.0, color);
    }
    let favorite = if profile.favorite {
        i18n::REMOVE_FAVORITE
    } else {
        i18n::ADD_FAVORITE
    };
    if hovered {
        let buttons = Rect::from_min_max(pos2(rect.right() - 80.0, rect.top()), rect.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(buttons), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal_centered(|ui| {
                if icons::star(ui, profile.favorite, tr(favorite)).clicked() {
                    action = Some(RowAction::Favorite);
                }
                if icon_button(ui, &icons::EDIT, tr(i18n::EDIT)).clicked() {
                    action = Some(RowAction::Edit);
                }
                if icon_button(ui, &icons::TRASH, tr(i18n::DELETE)).clicked() {
                    action = Some(RowAction::Delete);
                }
            });
        });
    }
    response.context_menu(|ui| {
        for (label, choice) in [
            (i18n::OPEN, RowAction::Open),
            (favorite, RowAction::Favorite),
            (i18n::EDIT, RowAction::Edit),
            (i18n::DELETE, RowAction::Delete),
        ] {
            if ui.button(tr(label)).clicked() {
                action = Some(choice);
                ui.close();
            }
        }
    });
    if response.clicked() && action.is_none() {
        action = Some(RowAction::Open);
    }
    (response, action)
}

/// The keyboard shortcuts, as the list shows them.
const SHORTCUTS: &[(&str, thunderdb_core::Text)] = &[
    ("Ctrl+Enter", i18n::SHORTCUT_RUN),
    ("Ctrl+Shift+Enter", i18n::SHORTCUT_RUN_ALL),
    ("Ctrl+Space", i18n::SHORTCUT_SUGGEST),
    ("Ctrl+E", i18n::SHORTCUT_EXPLAIN),
    ("Ctrl+Shift+F", i18n::SHORTCUT_FORMAT),
    ("Ctrl+S", i18n::SHORTCUT_SAVE_VALUE),
    ("Ctrl+C", i18n::DRAG_TO_SELECT),
    ("Enter", i18n::SHORTCUT_ENTER),
    ("Esc", i18n::SHORTCUT_ESCAPE),
    ("Ctrl+Tab / Ctrl+Shift+Tab", i18n::SHORTCUT_TABS),
    ("Ctrl+W", i18n::SHORTCUT_CLOSE_TAB),
    ("Ctrl+,", i18n::SHORTCUT_SETTINGS),
    ("F1 / Ctrl+/", i18n::SHORTCUT_HELP),
    ("F12", i18n::SHORTCUT_PERF),
];

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use thunderdb_core::secrets::MemoryStore;

    fn harness(
        dir: &std::path::Path,
        keyring: &Arc<MemoryStore>,
    ) -> Harness<'static, Option<Shell>> {
        let dir = dir.to_owned();
        let keyring = Arc::clone(keyring);
        let mut harness = Harness::builder()
            .with_size(vec2(1100.0, 900.0))
            .build_ui_state(
                move |ui, shell: &mut Option<Shell>| {
                    let shell = shell.get_or_insert_with(|| {
                        Shell::new(ui.ctx(), dir.clone(), keyring.clone(), Some(Scene::Table))
                            .unwrap()
                    });
                    shell.logic(ui.ctx());
                    shell.ui(ui);
                },
                None,
            );
        settle(&mut harness, |s| s.profiles.is_some());
        harness
    }

    /// Advances frames until the background threads have answered.
    fn settle(harness: &mut Harness<'_, Option<Shell>>, ready: impl Fn(&Shell) -> bool) {
        let limit = Instant::now() + Duration::from_secs(20);
        while !harness.state().as_ref().is_some_and(&ready) {
            assert!(
                Instant::now() < limit,
                "the interface didn't reach the expected state"
            );
            harness.step();
            std::thread::sleep(Duration::from_millis(2));
        }
        harness.run_steps(3);
    }

    #[test]
    fn create_open_and_delete_a_profile() {
        let dir = tempfile::tempdir().unwrap();
        let keyring = Arc::new(MemoryStore::default());
        let mut h = harness(dir.path(), &keyring);

        // From "All" it first asks for the kind; the last "Redis" is the dialog's, not the sidebar's.
        h.get_by_label(tr(i18n::NEW_CONNECTION)).click();
        h.run_steps(3);
        h.get_by_label(tr(i18n::CONNECTION_TYPE));
        h.get_all_by_label("Redis").last().unwrap().click();
        h.run_steps(3);
        assert!(!h.state().as_ref().unwrap().choosing_module);
        // Without a name it isn't saved and it says why.
        h.get_by_label(tr(i18n::SAVE)).click();
        h.run_steps(3);
        h.get_by_label(tr(i18n::REQUIRED_NAME));

        let name = h.get_by_role_and_label(egui::accesskit::Role::TextInput, tr(i18n::NAME));
        name.focus();
        name.type_text("pruebas");
        h.run_steps(2);
        let password = h.get_by_role_and_label(egui::accesskit::Role::PasswordInput, "Contraseña");
        password.focus();
        password.type_text("s3creto");
        h.run_steps(2);
        h.get_by_label(tr(i18n::SAVE)).click();
        settle(&mut h, |s| s.profiles.iter().flatten().count() == 1);

        let disk = std::fs::read_to_string(dir.path().join("profiles.json")).unwrap();
        assert!(
            disk.contains("pruebas") && !disk.contains("s3creto"),
            "{disk}"
        );
        let id = h.state().as_ref().unwrap().profiles.as_ref().unwrap()[0].id;
        let stored = keyring.get(id, "password").unwrap().unwrap();
        assert_eq!(stored.expose(), "s3creto");

        h.get_by_label("pruebas").click();
        settle(&mut h, |s| s.tabs.len() == 1);
        h.state_mut()
            .as_mut()
            .unwrap()
            .send(StorageCmd::DeleteProfile(id));
        settle(&mut h, |s| s.tabs.is_empty());
        assert_eq!(keyring.get(id, "password").unwrap(), None);
    }

    /// "All" lists every kind, a favorite goes to its own group and a row dragged above another
    /// one is saved in that place.
    #[test]
    fn favorites_kinds_and_dragging() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = harness(dir.path(), &Arc::default());
        let mut profiles = Vec::new();
        for (name, module) in [
            (
                "uno",
                &thunderdb_redis::RedisModule as &dyn thunderdb_core::Module,
            ),
            ("dos", &thunderdb_redis::RedisModule),
            ("tres", &thunderdb_postgres::PostgresModule),
        ] {
            let mut profile = Profile::new(module);
            profile.name = name.into();
            profiles.push(profile.id);
            let save = StorageCmd::SaveProfile {
                profile,
                secrets: BTreeMap::new(),
            };
            h.state_mut().as_mut().unwrap().send(save);
        }
        settle(&mut h, |s| s.profiles.iter().flatten().count() == 3);
        h.get_by_label("tres");
        h.get_by_label("Redis").click();
        h.run_steps(3);
        assert!(h.query_by_label("tres").is_none());
        h.get_by_label(tr(i18n::ALL_CONNECTIONS)).click();
        h.run_steps(3);

        h.get_by_label("dos").hover();
        h.run_steps(2);
        h.get_by_label(tr(i18n::ADD_FAVORITE)).click();
        h.run_steps(3);
        h.get_by_label(tr(i18n::FAVORITE_CONNECTIONS));
        let file = dir.path().join("profiles.json");
        let limit = Instant::now() + Duration::from_secs(20);
        while !std::fs::read_to_string(&file).is_ok_and(|s| s.contains("\"favorite\"")) {
            assert!(Instant::now() < limit, "the favorite wasn't saved");
            h.step();
            std::thread::sleep(Duration::from_millis(5));
        }

        // "tres" is dragged above "uno", in the other group.
        let from = h.get_by_label("tres").rect().center();
        let to = h.get_by_label("uno").rect().center_top() + vec2(0.0, 4.0);
        h.hover_at(from);
        h.run_steps(1);
        h.drag_at(from);
        h.run_steps(1);
        for step in 1..=6 {
            h.hover_at(from.lerp(to, step as f32 / 6.0));
            h.run_steps(1);
        }
        h.event(egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        h.run_steps(3);
        let names = |s: &Shell| -> Vec<String> {
            s.profiles
                .iter()
                .flatten()
                .map(|p| p.name.clone())
                .collect()
        };
        assert_eq!(names(h.state().as_ref().unwrap()), ["tres", "uno", "dos"]);
        let limit = Instant::now() + Duration::from_secs(20);
        loop {
            let disk = std::fs::read_to_string(&file).unwrap_or_default();
            if disk.find("tres") < disk.find("uno") {
                break;
            }
            assert!(Instant::now() < limit, "the order wasn't saved: {disk}");
            h.step();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn moving_a_profile() {
        let mut profiles: Vec<Profile> = (0..4)
            .map(|i| {
                let mut p = Profile::new(&thunderdb_redis::RedisModule);
                p.name = i.to_string();
                p
            })
            .collect();
        let id = |profiles: &[Profile], i: usize| profiles[i].id;
        let names =
            |profiles: &[Profile]| -> String { profiles.iter().map(|p| p.name.as_str()).collect() };
        let (a, d) = (id(&profiles, 0), id(&profiles, 3));
        assert!(move_profile(&mut profiles, a, d, true));
        assert_eq!(names(&profiles), "1230");
        let first = id(&profiles, 0);
        assert!(move_profile(&mut profiles, a, first, false));
        assert_eq!(names(&profiles), "0123");
        assert!(!move_profile(&mut profiles, a, a, false));
        assert!(!move_profile(&mut profiles, a, ProfileId::random(), false));
        assert_eq!(names(&profiles), "0123");
    }

    /// The status bar opens the settings as a tab; a theme chosen on its card is saved, the
    /// logo goes back, and the version in the bar opens "About".
    #[test]
    fn settings_from_the_status_bar() {
        let dir = tempfile::tempdir().unwrap();
        let keyring = Arc::new(MemoryStore::default());
        let mut h = harness(dir.path(), &keyring);

        h.get_by_label(tr(i18n::SETTINGS)).click();
        h.run_steps(3);
        assert!(h.state().as_ref().unwrap().prefs.open);
        h.get_by_label(tr(i18n::APPEARANCE)).click();
        h.run_steps(3);
        h.get_by_label(tr(i18n::THEME_LIGHT)).click();
        h.run_steps(3);
        let file = dir.path().join("settings.json");
        let limit = Instant::now() + Duration::from_secs(20);
        while !std::fs::read_to_string(&file).is_ok_and(|s| s.contains("\"light\"")) {
            assert!(Instant::now() < limit, "the theme wasn't saved");
            h.step();
            std::thread::sleep(Duration::from_millis(5));
        }

        // The logo and the name go back home.
        h.get_by_role_and_label(Role::Button, "ThunderDB").click();
        h.run_steps(3);
        assert!(!h.state().as_ref().unwrap().prefs.open);
        h.get_by_label(tr(i18n::EMPTY_BODY));

        h.get_by_label(&format!("v{}", update::current())).click();
        h.run_steps(3);
        h.get_by_label(&format!("{} {}", tr(i18n::VERSION), update::current()));
        h.get_by_label(tr(i18n::CHECK_NOW));
        // Escape leaves too.
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert!(!h.state().as_ref().unwrap().prefs.open);
    }

    #[test]
    #[ignore = "needs dev/compose.yaml"]
    fn redis_keys_from_the_interface() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = harness(dir.path(), &Arc::default());
        let mut profile = Profile::new(&thunderdb_redis::RedisModule);
        profile.name = "claves".into();
        profile.config.insert("port".into(), 6390.into());
        profile.config.insert("database".into(), 13.into());
        let save = StorageCmd::SaveProfile {
            profile,
            secrets: BTreeMap::new(),
        };
        h.state_mut().as_mut().unwrap().send(save);
        settle(&mut h, |s| s.profiles.iter().flatten().count() == 1);
        h.get_by_label("claves").click();
        h.run_steps(2);
        let connected = |s: &Shell| {
            let mut tabs = s.tabs.iter();
            tabs.any(|t| t.view.status() == ConnStatus::Connected)
        };
        settle(&mut h, connected);

        // Waits for a text to appear (or disappear).
        let wait = |h: &mut Harness<'_, Option<Shell>>, text: &str, there: bool| {
            for _ in 0..500 {
                if h.query_all_by_label_contains(text).next().is_some() == there {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
                h.run_steps(1);
            }
            panic!("{text}: {there}");
        };
        let write = |h: &mut Harness<'_, Option<Shell>>, text: &str| {
            h.event(egui::Event::Text(text.into()));
            h.run_steps(2);
        };

        h.get_by_label(tr(i18n::NEW_KEY)).click();
        h.run_steps(3);
        // Different every time: a half-finished test may have left its own behind.
        write(&mut h, &unique_name());
        h.get_by_label("hash").click();
        h.run_steps(2);
        h.get_by_label(tr(i18n::FIELD)).click();
        h.run_steps(2);
        write(&mut h, "color");
        h.get_by_label(tr(i18n::SAVE)).click();
        h.run_steps(2);
        wait(&mut h, tr(i18n::SAVE), false);
        wait(&mut h, tr(i18n::ADD), true);

        // It opens by itself; another identical one can't be created.
        h.get_by_label(tr(i18n::ADD)).click();
        h.run_steps(3);
        // The other "Campo" is the table header.
        h.get_all_by_label(tr(i18n::FIELD)).last().unwrap().click();
        h.run_steps(2);
        write(&mut h, "color");
        h.key_press_modifiers(egui::Modifiers::COMMAND, Key::S);
        wait(&mut h, tr(thunderdb_redis::edit::ITEM_EXISTS), true);
        // With something typed, Escape doesn't close.
        h.key_press(Key::Escape);
        h.run_steps(3);
        assert!(unsaved(&h));
        h.get_by_label(tr(i18n::CANCEL)).click();
        h.run_steps(3);
        assert!(!unsaved(&h));

        h.get_by_label(tr(i18n::DELETE)).click();
        h.run_steps(3);
        wait(&mut h, tr(i18n::DELETE_KEY), true);
        h.get_all_by_label(tr(i18n::DELETE)).last().unwrap().click();
        h.run_steps(2);
        wait(&mut h, tr(i18n::ADD), false);
        h.state_mut().as_mut().unwrap().shutdown();
    }

    fn unique_name() -> String {
        let now = std::time::SystemTime::now();
        let since = now.duration_since(std::time::UNIX_EPOCH).unwrap();
        format!("t-{}", since.as_nanos())
    }

    fn unsaved(h: &Harness<'_, Option<Shell>>) -> bool {
        let shell = h.state().as_ref().unwrap();
        shell.tabs[0].view.close_guard().is_some()
    }

    /// End to end: test the data, save, connect, use the console and close.
    #[test]
    #[ignore = "needs dev/compose.yaml"]
    fn redis_console_from_the_interface() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = harness(dir.path(), &Arc::default());
        let mut profile = Profile::new(&thunderdb_redis::RedisModule);
        profile.name = "local".into();
        profile.config.insert("port".into(), 6391.into());
        profile.config.insert("database".into(), 12.into());
        let id = profile.id;
        let password =
            BTreeMap::from([("password".to_owned(), Some(Secret::new("clave-antigua")))]);
        h.state_mut()
            .as_mut()
            .unwrap()
            .send(StorageCmd::SaveProfile {
                profile,
                secrets: password,
            });
        settle(&mut h, |s| s.profiles.iter().flatten().count() == 1);

        // When editing, the test uses the password that is in the keyring.
        h.get_by_label("local").hover();
        h.run_steps(2);
        h.get_by_label(tr(i18n::EDIT)).click();
        h.run_steps(3);
        h.get_by_label(tr(i18n::TEST_CONNECTION)).click();
        h.run_steps(2);
        settle(&mut h, |s| s.testing.is_none());
        assert!(h.query_by_label_contains(tr(i18n::TEST_OK)).is_some());
        h.get_by_label(tr(i18n::CANCEL)).click();
        h.run_steps(3);

        h.get_by_label("local").click();
        h.run_steps(2);
        settle(&mut h, |s| {
            s.tabs
                .first()
                .is_some_and(|t| t.view.status() == ConnStatus::Connected)
        });
        // The explorer loads by itself. Database 12 has a key.
        settle(&mut h, |s| s.tabs[0].view.status() == ConnStatus::Connected);
        h.get_by_label(tr(i18n::CONSOLE)).click();
        h.run_steps(3);
        let run = |h: &mut Harness<'_, Option<Shell>>, line: &str| {
            h.event(egui::Event::Text(line.into()));
            h.run_steps(2);
            h.key_press(Key::Enter);
            h.run_steps(2);
        };
        let connected = |s: &Shell| s.tabs[0].view.status() == ConnStatus::Connected;
        run(&mut h, "SET t:ui 1");
        settle(&mut h, connected);
        run(&mut h, "CONFIG SET requirepass clave-antigua");
        h.run_steps(2);
        settle(&mut h, connected);
        // It asks for confirmation and doesn't show the password.
        h.get_by_label(tr(i18n::RUN_DANGEROUS));
        assert!(h.query_by_label_contains("clave-antigua").is_none());
        h.get_by_label(tr(i18n::CANCEL)).click();
        h.run_steps(3);
        run(&mut h, "MULTI");
        settle(&mut h, |s| s.tabs[0].view.close_guard().is_some());
        run(&mut h, "DISCARD");
        settle(&mut h, |s| s.tabs[0].view.close_guard().is_none());
        run(&mut h, "FLUSHDB");
        settle(&mut h, connected);
        h.get_by_label(tr(i18n::RUN)).click();
        h.run_steps(3);
        settle(&mut h, connected);

        h.state_mut().as_mut().unwrap().shutdown();
        let path = dir.path().join("history").join(format!("{id}.json"));
        let history = std::fs::read_to_string(path).unwrap();
        assert!(history.contains("SET t:ui 1") && history.contains("FLUSHDB"));
        assert!(!history.contains("clave-antigua"), "{history}");
    }

    /// End to end with PostgreSQL: test, connect, autocomplete, run and see the error.
    #[test]
    #[ignore = "needs dev/compose.yaml"]
    fn postgres_from_the_interface() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = harness(dir.path(), &Arc::default());
        let mut profile = Profile::new(&thunderdb_postgres::PostgresModule);
        profile.name = "pg".into();
        profile.config.insert("port".into(), 5440.into());
        // Logs in without a password (dev/compose.yaml).
        profile.config.insert("username".into(), "invitado".into());
        let id = profile.id;
        let save = StorageCmd::SaveProfile {
            profile,
            secrets: BTreeMap::new(),
        };
        h.state_mut().as_mut().unwrap().send(save);
        settle(&mut h, |s| s.profiles.iter().flatten().count() == 1);
        // The sidebar shows the connections of the chosen module.
        h.get_by_label("PostgreSQL").click();
        h.run_steps(2);

        h.get_by_label("pg").hover();
        h.run_steps(2);
        h.get_by_label(tr(i18n::EDIT)).click();
        h.run_steps(3);
        h.get_by_label(tr(i18n::TEST_CONNECTION)).click();
        h.run_steps(2);
        settle(&mut h, |s| s.testing.is_none());
        assert!(h.query_by_label_contains(tr(i18n::TEST_OK)).is_some());
        h.get_by_label(tr(i18n::CANCEL)).click();
        h.run_steps(3);

        h.get_by_label("pg").click();
        h.run_steps(2);
        let connected = |s: &Shell| {
            s.tabs
                .first()
                .is_some_and(|t| t.view.status() == ConnStatus::Connected)
        };
        settle(&mut h, connected);
        // The query tab has its own connection: until it is ready, Ctrl+Enter does nothing.
        settle(&mut h, |s| s.tabs.first().is_some_and(|t| t.view.settled()));
        let wait = |h: &mut Harness<'_, Option<Shell>>, text: &str| {
            // By time and not by rounds: the CI machines are slow and run several tests at once.
            // On failure, any error that is shown says what went wrong.
            let limit = Instant::now() + Duration::from_secs(20);
            while Instant::now() < limit {
                if h.query_all_by_label_contains(text).next().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
                h.run_steps(1);
            }
            let shown: Vec<String> = h
                .query_all_by_label_contains(tr(thunderdb_postgres::conn::QUERY_FAILED))
                .map(|n| format!("{n:?}"))
                .collect();
            panic!("{text} never showed up {shown:?}");
        };
        let write = |h: &mut Harness<'_, Option<Shell>>, text: &str| {
            h.event(egui::Event::Text(text.into()));
            h.run_steps(2);
        };

        // The editor has focus when the tab opens. Suggestions are accepted with Enter.
        write(&mut h, "select 1 as uno, nul");
        h.get_by_label("null");
        h.key_press(Key::Enter);
        h.run_steps(2);
        write(&mut h, " as nada");
        h.key_press_modifiers(egui::Modifiers::COMMAND, Key::Enter);
        h.run_steps(2);
        wait(&mut h, "SELECT · 1");

        write(&mut h, ";\nselect nada from no_existe");
        h.key_press_modifiers(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            Key::Enter,
        );
        h.run_steps(2);
        wait(&mut h, tr(thunderdb_postgres::conn::QUERY_FAILED));
        wait(&mut h, "no_existe");

        h.state_mut().as_mut().unwrap().shutdown();
        let path = dir.path().join("history").join(format!("{id}.json"));
        let history = std::fs::read_to_string(path).unwrap();
        assert!(
            history.contains("select 1 as uno, null as nada"),
            "{history}"
        );
    }

    #[test]
    fn every_gallery_scene_draws() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = harness(dir.path(), &Arc::default());
        h.state_mut().as_mut().unwrap().open_gallery();
        settle(&mut h, |s| s.tabs[0].view.status() == ConnStatus::Connected);
        for (_, scene) in crate::modules::gallery::SCENES {
            h.get_by_label(scene).click();
            h.run_steps(4);
        }
    }
}
