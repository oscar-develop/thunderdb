//! ThunderDB palette: warm blacks and the logo's amber as the only accent.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Theme, vec2,
};
use thunderdb_core::settings::ThemeChoice;

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub raised: Color32,
    pub hover: Color32,
    pub line: Color32,
    pub ink: Color32,
    pub muted: Color32,
    /// Brand fill; `on_accent` goes on top of it.
    pub accent: Color32,
    pub on_accent: Color32,
    /// Accent with enough contrast for text and thin strokes.
    pub accent_ink: Color32,
    pub selection: Color32,
    pub error: Color32,
    pub ok: Color32,
    pub key: Color32,
    pub string: Color32,
    pub number: Color32,
    /// ObjectId and other database-specific types.
    pub special: Color32,
    pub dark: bool,
}

const AMBER: Color32 = Color32::from_rgb(255, 193, 7);

/// Corners of buttons, fields and cards.
pub const RADIUS: u8 = 7;
const RADIUS_MENU: u8 = 9;
const RADIUS_WINDOW: u8 = 12;

pub const DARK: Palette = Palette {
    bg: Color32::from_rgb(18, 18, 20),
    panel: Color32::from_rgb(24, 24, 27),
    raised: Color32::from_rgb(35, 35, 39),
    hover: Color32::from_rgb(44, 44, 49),
    line: Color32::from_rgb(46, 46, 51),
    ink: Color32::from_rgb(237, 237, 239),
    muted: Color32::from_rgb(154, 154, 163),
    accent: AMBER,
    on_accent: Color32::from_rgb(26, 20, 0),
    accent_ink: AMBER,
    selection: Color32::from_rgb(66, 54, 18),
    error: Color32::from_rgb(255, 122, 115),
    ok: Color32::from_rgb(94, 212, 138),
    key: Color32::from_rgb(138, 190, 255),
    string: Color32::from_rgb(160, 214, 150),
    number: Color32::from_rgb(245, 178, 122),
    special: Color32::from_rgb(242, 135, 105),
    dark: true,
};

pub const LIGHT: Palette = Palette {
    bg: Color32::from_rgb(255, 255, 255),
    panel: Color32::from_rgb(246, 246, 247),
    raised: Color32::from_rgb(234, 234, 237),
    hover: Color32::from_rgb(225, 225, 229),
    line: Color32::from_rgb(216, 216, 221),
    ink: Color32::from_rgb(27, 27, 31),
    muted: Color32::from_rgb(98, 98, 108),
    accent: AMBER,
    on_accent: Color32::from_rgb(26, 20, 0),
    accent_ink: Color32::from_rgb(138, 90, 0),
    selection: Color32::from_rgb(255, 236, 179),
    error: Color32::from_rgb(190, 38, 38),
    ok: Color32::from_rgb(22, 128, 61),
    key: Color32::from_rgb(20, 90, 180),
    string: Color32::from_rgb(32, 115, 50),
    number: Color32::from_rgb(165, 80, 10),
    special: Color32::from_rgb(178, 58, 30),
    dark: false,
};

pub fn palette(ui: &egui::Ui) -> &'static Palette {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

pub fn mono() -> FontId {
    FontId::new(12.5, FontFamily::Monospace)
}

pub fn body() -> FontId {
    FontId::new(13.5, FontFamily::Proportional)
}

pub fn small() -> FontId {
    FontId::new(11.5, FontFamily::Proportional)
}

pub fn install(ctx: &egui::Context) {
    for (theme, p) in [(Theme::Dark, &DARK), (Theme::Light, &LIGHT)] {
        ctx.style_mut_of(theme, |style| {
            style.text_styles = [
                (TextStyle::Small, small()),
                (TextStyle::Body, body()),
                (TextStyle::Button, body()),
                (
                    TextStyle::Heading,
                    FontId::new(18.0, FontFamily::Proportional),
                ),
                (TextStyle::Monospace, mono()),
            ]
            .into();
            style.spacing.item_spacing = vec2(8.0, 6.0);
            style.spacing.button_padding = vec2(11.0, 4.0);
            style.spacing.interact_size.y = 26.0;
            style.spacing.window_margin = Margin::same(18);
            style.spacing.menu_margin = Margin::same(6);
            style.spacing.combo_width = 120.0;
            let v = &mut style.visuals;
            v.panel_fill = p.panel;
            v.window_fill = p.panel;
            v.window_stroke = Stroke::new(1.0, p.line);
            v.window_corner_radius = CornerRadius::same(RADIUS_WINDOW);
            v.menu_corner_radius = CornerRadius::same(RADIUS_MENU);
            // Soft shadows: very blurred and barely offset.
            let shadow = Color32::from_black_alpha(if p.dark { 110 } else { 38 });
            v.window_shadow = Shadow {
                offset: [0, 8],
                blur: 28,
                spread: 0,
                color: shadow,
            };
            v.popup_shadow = Shadow {
                offset: [0, 4],
                blur: 16,
                spread: 0,
                color: shadow,
            };
            v.extreme_bg_color = p.bg;
            v.text_edit_bg_color = Some(p.bg);
            v.faint_bg_color = p.raised;
            v.weak_text_color = Some(p.muted);
            v.hyperlink_color = p.accent_ink;
            v.error_fg_color = p.error;
            v.warn_fg_color = p.accent_ink;
            v.selection.bg_fill = p.selection;
            v.selection.stroke = Stroke::new(1.0, p.accent_ink);
            let w = &mut v.widgets;
            for (state, fill, border, ink) in [
                (&mut w.noninteractive, p.panel, p.line, p.ink),
                (&mut w.inactive, p.raised, p.line, p.ink),
                (&mut w.hovered, p.hover, p.muted, p.ink),
                (&mut w.active, p.hover, p.accent_ink, p.ink),
                (&mut w.open, p.hover, p.line, p.ink),
            ] {
                state.bg_fill = fill;
                state.weak_bg_fill = fill;
                state.bg_stroke = Stroke::new(1.0, border);
                state.fg_stroke = Stroke::new(1.0, ink);
                state.corner_radius = CornerRadius::same(RADIUS);
                state.expansion = 0.0;
            }
        });
    }
}

pub fn apply(ctx: &egui::Context, choice: ThemeChoice, zoom_percent: u16) {
    ctx.set_theme(match choice {
        ThemeChoice::Dark => egui::ThemePreference::Dark,
        ThemeChoice::Light => egui::ThemePreference::Light,
        ThemeChoice::System => egui::ThemePreference::System,
    });
    ctx.set_zoom_factor(f32::from(zoom_percent) / 100.0);
}

/// Button for the main action, in the brand colour.
pub fn primary_button(ui: &egui::Ui, text: &str) -> egui::Button<'static> {
    let p = palette(ui);
    egui::Button::new(egui::RichText::new(text).color(p.on_accent))
        .fill(p.accent)
        .stroke(Stroke::NONE)
}

/// Modal window with the margin and border shared by all dialogs.
pub fn dialog(ctx: &egui::Context, name: &'static str) -> egui::Modal {
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(Margin::same(20));
    egui::Modal::new(egui::Id::unique(name)).frame(frame)
}

/// Whether Enter sends the dialog this frame: it ended a one-line field (which lets the focus go)
/// or nothing had the focus. Ctrl+Enter always, also from a multi-line field.
pub fn enter_submits(ui: &egui::Ui) -> bool {
    let free = ui.memory(|m| m.focused().is_none());
    ui.input(|i| i.key_pressed(egui::Key::Enter) && (i.modifiers.command || free))
}

/// Keeps the colour of the native title bar in step with the theme.
///
/// egui already tells the window when the theme changes, but at startup it does so before the
/// window is shown and Windows keeps painting the title bar dark until the focus moves. So the
/// theme is told again once the window has the focus, which repaints it.
#[derive(Default)]
pub struct TitleBar {
    sent: Option<egui::SystemTheme>,
}

impl TitleBar {
    pub fn sync(&mut self, ctx: &egui::Context) {
        let wanted = match ctx.options(|o| o.theme_preference) {
            egui::ThemePreference::Dark => egui::SystemTheme::Dark,
            egui::ThemePreference::Light => egui::SystemTheme::Light,
            egui::ThemePreference::System => egui::SystemTheme::SystemDefault,
        };
        let focused = ctx.input(|i| i.viewport().focused == Some(true));
        if focused && self.sent != Some(wanted) {
            self.sent = Some(wanted);
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(wanted));
        }
    }
}
