//! The settings page: general options, appearance, and "about" with the version and the
//! updates. It opens in the content area, as one more tab next to the connections.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Frame, Margin, Painter, ProgressBar, Rect, Response,
    RichText, Role, ScrollArea, Sense, Slider, Stroke, StrokeKind, TextureHandle, Ui, WidgetInfo,
    vec2,
};
use thunderdb_core::Lang;
use thunderdb_core::settings::{Settings, ThemeChoice};
use tokio::sync::oneshot::{self, error::TryRecvError};

use crate::help::Help;
use crate::i18n::{self, tr};
use crate::registry::AppCx;
use crate::theme::{self, Palette, palette, primary_button};
use crate::update::{self, Checked, Install, Progress, Release};
use crate::widgets::controls;
use crate::widgets::icons;

/// Width of the list of sections.
const NAV: f32 = 190.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    General,
    Appearance,
    Help,
    About,
}

enum Updates {
    Idle,
    Checking(oneshot::Receiver<Checked>),
    UpToDate,
    Failed(String),
    Available(Release),
    Downloading(Release, oneshot::Receiver<Result<PathBuf, String>>),
    /// Downloaded: ThunderDB has to close to install it, or to open it if it is installed.
    Ready(Release, PathBuf),
    InstallFailed(Release, String),
}

pub struct Preferences {
    pub open: bool,
    section: Section,
    help: Help,
    updates: Updates,
    progress: Arc<Progress>,
    install: Install,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            open: false,
            section: Section::General,
            help: Help::default(),
            updates: Updates::Idle,
            progress: Arc::default(),
            install: Install::detect(),
        }
    }
}

impl Preferences {
    pub fn show_section(&mut self, section: Section) {
        self.open = true;
        self.section = section;
    }

    /// Asks GitHub now, unless it is already being asked or downloading.
    pub fn check(&mut self, cx: &AppCx) {
        if matches!(
            self.updates,
            Updates::Idle | Updates::UpToDate | Updates::Failed(_)
        ) {
            let check = update::check(&cx.runtime, Arc::clone(&cx.waker));
            self.updates = Updates::Checking(check);
        }
    }

    /// A new version found at startup.
    pub fn found(&mut self, release: Release) {
        if matches!(self.updates, Updates::Idle | Updates::Checking(_)) {
            self.updates = Updates::Available(release);
        }
    }

    /// The new version known, if there is one and it isn't installed yet.
    pub fn available(&self) -> Option<&Release> {
        match &self.updates {
            Updates::Available(r)
            | Updates::Downloading(r, _)
            | Updates::Ready(r, _)
            | Updates::InstallFailed(r, _) => Some(r),
            _ => None,
        }
    }

    /// Whether this copy can install a new version by itself.
    pub fn can_install(&self) -> bool {
        self.install != Install::Other
    }

    /// Downloads `release` and installs it; once ready, ThunderDB is asked to close.
    pub fn install(&mut self, cx: &AppCx, release: Release) {
        if !self.can_install() {
            return;
        }
        self.progress = Arc::default();
        let download = update::download(
            &cx.runtime,
            Arc::clone(&cx.waker),
            self.install.clone(),
            release.version.clone(),
            Arc::clone(&self.progress),
        );
        self.updates = Updates::Downloading(release, download);
    }

    /// The update to finish when ThunderDB closes: how, and with which file.
    pub fn update_ready(&self) -> Option<(&Install, &std::path::Path)> {
        match &self.updates {
            Updates::Ready(_, path) => Some((&self.install, path)),
            _ => None,
        }
    }

    /// Reads the answers of the background work. `true` when the installer is ready and
    /// ThunderDB should close to install it.
    pub fn poll(&mut self) -> bool {
        match &mut self.updates {
            Updates::Checking(rx) => match rx.try_recv() {
                Ok(Ok(Some(release))) => self.updates = Updates::Available(release),
                Ok(Ok(None)) => self.updates = Updates::UpToDate,
                Ok(Err(e)) => self.updates = Updates::Failed(e),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Closed) => self.updates = Updates::Idle,
            },
            Updates::Downloading(release, rx) => {
                let release = release.clone();
                match rx.try_recv() {
                    Ok(Ok(path)) => {
                        self.updates = Updates::Ready(release, path);
                        return true;
                    }
                    Ok(Err(e)) => self.updates = Updates::InstallFailed(release, e),
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Closed) => {
                        self.updates = Updates::InstallFailed(release, String::new());
                    }
                }
            }
            _ => {}
        }
        false
    }

    /// The settings page, in the content area. `close_app` is set when the user asks to
    /// restart now to install.
    pub fn page(
        &mut self,
        ui: &mut Ui,
        settings: &mut Settings,
        logo: Option<&TextureHandle>,
        cx: &AppCx,
        close_app: &mut bool,
    ) {
        ScrollArea::vertical()
            .id_salt("settings-page")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin::symmetric(32, 26))
                    .show(ui, |ui| {
                        ui.label(RichText::new(tr(i18n::SETTINGS)).font(theme::semibold(24.0)));
                        ui.add_space(16.0);
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(NAV);
                                ui.spacing_mut().item_spacing.y = 2.0;
                                self.navigation(ui);
                            });
                            ui.add_space(22.0);
                            ui.vertical(|ui| {
                                ui.set_width(ui.available_width().min(720.0));
                                match self.section {
                                    Section::General => general(ui, settings),
                                    Section::Appearance => appearance(ui, settings),
                                    Section::Help => self.help.ui(ui),
                                    Section::About => self.about(ui, logo, cx, close_app),
                                }
                            });
                        });
                    });
            });
    }

    /// The sections, down the left side.
    fn navigation(&mut self, ui: &mut Ui) {
        for (section, icon, name) in [
            (Section::General, &icons::SLIDERS, i18n::GENERAL),
            (Section::Appearance, &icons::SUN, i18n::APPEARANCE),
            (Section::Help, &icons::HELP, i18n::HELP),
            (Section::About, &icons::INFO, i18n::ABOUT),
        ] {
            if controls::nav_item(ui, icon, tr(name), self.section == section).clicked() {
                self.section = section;
            }
        }
    }

    fn about(
        &mut self,
        ui: &mut Ui,
        logo: Option<&TextureHandle>,
        cx: &AppCx,
        close_app: &mut bool,
    ) {
        let p = palette(ui);
        ui.horizontal(|ui| {
            if let Some(logo) = logo {
                ui.image((logo.id(), vec2(64.0, 64.0)));
                ui.add_space(8.0);
            }
            ui.vertical(|ui| {
                ui.add_space(4.0);
                ui.label(RichText::new("ThunderDB").font(theme::semibold(22.0)));
                ui.label(
                    RichText::new(format!("{} {}", tr(i18n::VERSION), update::current()))
                        .color(p.muted),
                );
                ui.label(tr(i18n::ABOUT_BLURB));
            });
        });
        ui.add_space(18.0);
        controls::card(ui, |ui| self.updates_ui(ui, cx, close_app));
        ui.add_space(18.0);
        for (text, url) in [
            (tr(i18n::OPEN_GITHUB), update::REPO_URL.to_owned()),
            (tr(i18n::WEBSITE), update::DOWNLOAD_PAGE.to_owned()),
            (
                tr(i18n::ALL_RELEASES),
                format!("{}/releases", update::REPO_URL),
            ),
            (
                tr(i18n::REPORT_ISSUE),
                format!("{}/issues", update::REPO_URL),
            ),
        ] {
            ui.hyperlink_to(text, url);
        }
        ui.add_space(14.0);
        ui.label(
            RichText::new(format!("{}\n© 2026 Thundercode", tr(i18n::LICENSE_LINE)))
                .small()
                .color(p.muted),
        );
    }

    fn updates_ui(&mut self, ui: &mut Ui, cx: &AppCx, close_app: &mut bool) {
        let p = palette(ui);
        let mut check = false;
        let mut install = None;
        ui.label(RichText::new(tr(i18n::UPDATES)).font(theme::semibold(13.5)));
        ui.add_space(6.0);
        match &self.updates {
            Updates::Idle => {
                ui.label(format!(
                    "{} {}",
                    tr(i18n::UPDATE_YOU_HAVE),
                    update::current()
                ));
            }
            Updates::Checking(_) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr(i18n::CHECKING));
                });
            }
            Updates::UpToDate => {
                ui.label(RichText::new(tr(i18n::UP_TO_DATE)).color(p.ok));
            }
            Updates::Failed(e) => {
                ui.label(RichText::new(tr(i18n::CHECK_FAILED)).color(p.error));
                ui.label(RichText::new(e).small().color(p.muted));
            }
            Updates::Available(release) => {
                self.available_ui(ui, release, &mut install);
            }
            Updates::Downloading(release, _) => {
                ui.label(format!("{} {}", tr(i18n::NEW_VERSION), release.version));
                if self.progress.installing.load(Ordering::Relaxed) {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(if self.install == Install::Deb {
                            tr(i18n::UPDATE_PASSWORD)
                        } else {
                            tr(i18n::UPDATE_INSTALLING)
                        });
                    });
                    return;
                }
                ui.label(tr(i18n::DOWNLOADING));
                let bar = match self.progress.fraction() {
                    Some(f) => ProgressBar::new(f).show_percentage(),
                    None => ProgressBar::new(0.0).animate(true),
                };
                ui.add(bar.desired_width(320.0));
            }
            Updates::Ready(..) => {
                ui.label(tr(i18n::UPDATE_INSTALLING));
                ui.add_space(6.0);
                if ui.add(primary_button(ui, tr(i18n::UPDATE_NOW))).clicked() {
                    *close_app = true;
                }
            }
            Updates::InstallFailed(release, e) => {
                ui.label(RichText::new(tr(i18n::UPDATE_FAILED)).color(p.error));
                if !e.is_empty() {
                    ui.label(RichText::new(e).small().color(p.muted));
                }
                ui.add_space(4.0);
                self.available_ui(ui, release, &mut install);
            }
        }
        if matches!(
            self.updates,
            Updates::Idle | Updates::UpToDate | Updates::Failed(_)
        ) {
            ui.add_space(8.0);
            check = ui.button(tr(i18n::CHECK_NOW)).clicked();
        }
        if check {
            self.check(cx);
        }
        if let Some(release) = install {
            self.install(cx, release);
        }
    }

    fn available_ui(&self, ui: &mut Ui, release: &Release, install: &mut Option<Release>) {
        ui.label(
            RichText::new(format!("{} {}", tr(i18n::NEW_VERSION), release.version))
                .font(theme::semibold(13.5)),
        );
        ui.label(format!(
            "{} {}",
            tr(i18n::UPDATE_YOU_HAVE),
            update::current()
        ));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if self.can_install() {
                if ui.add(primary_button(ui, tr(i18n::UPDATE_NOW))).clicked() {
                    *install = Some(release.clone());
                }
            } else if ui
                .add(primary_button(ui, tr(i18n::UPDATE_DOWNLOAD)))
                .clicked()
            {
                ui.ctx()
                    .open_url(egui::OpenUrl::new_tab(update::DOWNLOAD_PAGE));
            }
            if !release.notes_url.is_empty() && ui.button(tr(i18n::UPDATE_NOTES)).clicked() {
                ui.ctx()
                    .open_url(egui::OpenUrl::new_tab(&release.notes_url));
            }
        });
        if !self.can_install() {
            ui.label(
                RichText::new(tr(i18n::UPDATE_MANUAL))
                    .small()
                    .color(palette(ui).muted),
            );
        }
    }
}

fn general(ui: &mut Ui, s: &mut Settings) {
    field(ui, tr(i18n::LANGUAGE), |ui| {
        let languages = [
            (Lang::Es, "Castellano"),
            (Lang::Ca, "Català"),
            (Lang::En, "English"),
        ];
        controls::segmented(ui, "language", &mut s.lang, &languages);
    });
    field(ui, tr(i18n::UPDATES), |ui| {
        controls::toggle(ui, &mut s.check_updates, tr(i18n::CHECK_UPDATES));
    });
}

fn appearance(ui: &mut Ui, s: &mut Settings) {
    field(ui, tr(i18n::THEME), |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            for (choice, name) in [
                (ThemeChoice::Dark, i18n::THEME_DARK),
                (ThemeChoice::Light, i18n::THEME_LIGHT),
                (ThemeChoice::System, i18n::THEME_SYSTEM),
            ] {
                if theme_card(ui, choice, tr(name), s.theme == choice).clicked() {
                    s.theme = choice;
                }
            }
        });
    });
    field(ui, tr(i18n::ZOOM), |ui| {
        // Applied on release: changing the scale while dragging moves the control itself
        // under the mouse.
        let slider = Slider::new(&mut s.zoom_percent, 60..=200)
            .suffix(" %")
            .step_by(10.0)
            .update_while_editing(false);
        let zoom = ui.add(slider);
        if zoom.drag_stopped() || (zoom.changed() && !zoom.dragged()) {
            ui.ctx().set_zoom_factor(f32::from(s.zoom_percent) / 100.0);
        }
    });
}

/// A card with a setting: its name and its control below.
fn field(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    controls::card(ui, |ui| {
        ui.label(RichText::new(label).font(theme::semibold(13.5)));
        ui.add_space(4.0);
        add(ui);
    });
    ui.add_space(4.0);
}

/// A theme as a small picture of the window, with its name below.
fn theme_card(ui: &mut Ui, choice: ThemeChoice, name: &str, selected: bool) -> Response {
    let p = palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(150.0, 118.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, name));
    let painter = ui.painter();
    let picture = Rect::from_min_size(rect.min, vec2(rect.width(), 88.0));
    match choice {
        ThemeChoice::Dark => mini_window(painter, picture, &theme::DARK),
        ThemeChoice::Light => mini_window(painter, picture, &theme::LIGHT),
        ThemeChoice::System => {
            let middle = picture.center().x;
            mini_window(
                &painter.with_clip_rect(picture.with_max_x(middle)),
                picture,
                &theme::DARK,
            );
            mini_window(
                &painter.with_clip_rect(picture.with_min_x(middle)),
                picture,
                &theme::LIGHT,
            );
        }
    }
    let border = if selected {
        Stroke::new(2.0, p.accent)
    } else if response.hovered() || response.has_focus() {
        Stroke::new(1.0, p.muted)
    } else {
        Stroke::new(1.0, p.line)
    };
    painter.rect_stroke(picture, 8.0, border, StrokeKind::Outside);
    let color = if selected { p.accent_ink } else { p.ink };
    painter.text(
        picture.center_bottom() + vec2(0.0, 16.0),
        Align2::CENTER_CENTER,
        name,
        theme::body(),
        color,
    );
    response
}

/// A tiny window: sidebar, a few lines and a button, in the colours of `pal`.
fn mini_window(painter: &Painter, rect: Rect, pal: &Palette) {
    painter.rect_filled(rect, 8.0, pal.bg);
    let side = Rect::from_min_max(rect.min, rect.left_bottom() + vec2(rect.width() * 0.3, 0.0));
    painter.rect_filled(
        side,
        CornerRadius {
            nw: 8,
            sw: 8,
            ne: 0,
            se: 0,
        },
        pal.panel,
    );
    let bar = |painter: &Painter, x: f32, y: f32, w: f32, color: Color32| {
        painter.rect_filled(
            Rect::from_min_size(rect.min + vec2(x, y), vec2(w, 5.0)),
            2.5,
            color,
        );
    };
    for (i, w) in [26.0, 20.0, 24.0].into_iter().enumerate() {
        bar(painter, 8.0, 14.0 + i as f32 * 12.0, w, pal.muted);
    }
    let left = rect.width() * 0.3 + 10.0;
    painter.rect_filled(
        Rect::from_min_size(
            rect.min + vec2(left, 10.0),
            vec2(rect.width() - left - 10.0, 14.0),
        ),
        3.0,
        pal.raised,
    );
    for (i, w) in [70.0, 54.0, 62.0].into_iter().enumerate() {
        bar(painter, left, 34.0 + i as f32 * 11.0, w, pal.line);
    }
    bar(painter, left, 70.0, 28.0, pal.accent);
}
