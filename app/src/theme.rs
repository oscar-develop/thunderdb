//! ThunderDB palette: warm blacks and the logo's amber as the only accent.

use std::sync::Arc;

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
/// Corners of cards and of the rows that look like one.
pub const RADIUS_CARD: u8 = 10;
const RADIUS_MENU: u8 = 10;
const RADIUS_WINDOW: u8 = 14;
/// Height of buttons, fields and selectors, so they line up in a row.
pub const CONTROL: f32 = 28.0;

pub const DARK: Palette = Palette {
    bg: Color32::from_rgb(17, 17, 20),
    panel: Color32::from_rgb(24, 24, 28),
    raised: Color32::from_rgb(35, 35, 41),
    hover: Color32::from_rgb(46, 46, 53),
    line: Color32::from_rgb(45, 45, 52),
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
    panel: Color32::from_rgb(247, 247, 249),
    raised: Color32::from_rgb(238, 238, 241),
    hover: Color32::from_rgb(228, 228, 233),
    line: Color32::from_rgb(218, 218, 224),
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

/// The semibold family: titles, the main button and what is selected. egui's `strong` only
/// changes the colour.
const SEMIBOLD: &str = "semibold";

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// The font of the system, regular and semibold, ahead of egui's own, which stays behind it for
/// the characters it lacks. Only Windows has one at a known place; elsewhere, or if it can't be
/// read, both families are egui's.
fn system_font(fonts: &mut egui::FontDefinitions) {
    let mut semibold = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let dir = std::path::Path::new(&root).join("Fonts");
        let read = |file: &str| std::fs::read(dir.join(file)).ok();
        // Both or neither: a mix of two typefaces would look worse than either.
        if let (Some(regular), Some(bold)) = (read("segoeui.ttf"), read("seguisb.ttf")) {
            for (name, bytes) in [("system", regular), ("system-semibold", bold)] {
                fonts
                    .font_data
                    .insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
            }
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "system".into());
            semibold.insert(0, "system-semibold".into());
        }
    }
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), semibold);
}

pub fn install(ctx: &egui::Context) {
    // The monospace font has the arrows, triangles and dots the proportional one lacks.
    let mut fonts = egui::FontDefinitions::default();
    let first_mono = fonts
        .families
        .get(&FontFamily::Monospace)
        .and_then(|f| f.first())
        .cloned();
    if let (Some(first), Some(proportional)) = (
        first_mono,
        fonts.families.get_mut(&FontFamily::Proportional),
    ) {
        proportional.push(first);
    }
    system_font(&mut fonts);
    ctx.set_fonts(fonts);
    for (theme, p) in [(Theme::Dark, &DARK), (Theme::Light, &LIGHT)] {
        ctx.style_mut_of(theme, |style| {
            style.text_styles = [
                (TextStyle::Small, small()),
                (TextStyle::Body, body()),
                (TextStyle::Button, body()),
                (TextStyle::Heading, semibold(18.0)),
                (TextStyle::Monospace, mono()),
            ]
            .into();
            style.spacing.item_spacing = vec2(8.0, 6.0);
            style.spacing.button_padding = vec2(12.0, 4.0);
            style.spacing.interact_size.y = CONTROL;
            style.spacing.window_margin = Margin::same(20);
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
                offset: [0, 12],
                blur: 40,
                spread: 0,
                color: shadow,
            };
            v.popup_shadow = Shadow {
                offset: [0, 6],
                blur: 22,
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
    egui::Button::new(
        egui::RichText::new(text)
            .font(semibold(13.5))
            .color(p.on_accent),
    )
    .fill(p.accent)
    .stroke(Stroke::NONE)
}

/// Modal window with the margin and border shared by all dialogs.
pub fn dialog(ctx: &egui::Context, name: &'static str) -> egui::Modal {
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(Margin::same(22));
    egui::Modal::new(egui::Id::unique(name)).frame(frame)
}

/// The tallest the body of a dialog can be so that `rest` (its title, buttons and margins)
/// stays in sight in a low window.
pub fn dialog_height(ctx: &egui::Context, rest: f32) -> f32 {
    (ctx.content_rect().height() - rest).max(80.0)
}

/// The scrolling body of a dialog. It asks for its whole height from the first frame: otherwise
/// the dialog grows as it opens and its buttons move under the mouse.
pub fn dialog_scroll(ctx: &egui::Context, rest: f32) -> egui::ScrollArea {
    let height = dialog_height(ctx, rest);
    egui::ScrollArea::vertical()
        .max_height(height)
        .min_scrolled_height(height)
        .auto_shrink([false, true])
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

#[cfg(test)]
mod tests {
    use eframe::egui::{Context, FontId};

    /// Every character the interface writes has a glyph: egui would draw a box instead.
    #[test]
    fn every_character_of_the_interface_has_a_glyph() {
        let ctx = Context::default();
        super::install(&ctx);
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        let sources = [
            include_str!("i18n.rs"),
            include_str!("modules/gallery.rs"),
            include_str!("modules/mod.rs"),
            include_str!("modules/mongo/admin.rs"),
            include_str!("modules/mongo/collection.rs"),
            include_str!("modules/mongo/console.rs"),
            include_str!("modules/mongo/docview.rs"),
            include_str!("modules/mongo/filter_bar.rs"),
            include_str!("modules/mongo/mod.rs"),
            include_str!("modules/mongo/query_bar.rs"),
            include_str!("modules/postgres/data.rs"),
            include_str!("modules/postgres/explorer.rs"),
            include_str!("modules/postgres/mod.rs"),
            include_str!("modules/postgres/query.rs"),
            include_str!("modules/postgres/results.rs"),
            include_str!("modules/redis/detail.rs"),
            include_str!("modules/redis/forms.rs"),
            include_str!("modules/redis/key_filter.rs"),
            include_str!("modules/redis/keys.rs"),
            include_str!("modules/redis/mod.rs"),
            include_str!("modules/redis/pubsub.rs"),
            include_str!("modules/redis/server.rs"),
            include_str!("perf.rs"),
            include_str!("preferences.rs"),
            include_str!("registry.rs"),
            include_str!("shell.rs"),
            include_str!("widgets/autoclose.rs"),
            include_str!("widgets/choice.rs"),
            include_str!("widgets/confirm.rs"),
            include_str!("widgets/console.rs"),
            include_str!("widgets/controls.rs"),
            include_str!("widgets/editor.rs"),
            include_str!("widgets/form.rs"),
            include_str!("widgets/icons.rs"),
            include_str!("widgets/mod.rs"),
            include_str!("widgets/notices.rs"),
            include_str!("widgets/saved.rs"),
            include_str!("widgets/scroll.rs"),
            include_str!("widgets/suggest.rs"),
            include_str!("widgets/table.rs"),
            include_str!("widgets/tabs.rs"),
            include_str!("widgets/tree_view.rs"),
            include_str!("widgets/value_view.rs"),
            include_str!("widgets/wrap.rs"),
        ];
        let mut missing: Vec<char> = Vec::new();
        ctx.fonts_mut(|f| {
            for c in sources
                .iter()
                .flat_map(|s| s.chars())
                .filter(|c| !c.is_ascii())
            {
                if !f.has_glyph(&FontId::proportional(14.0), c) && !missing.contains(&c) {
                    missing.push(c);
                }
            }
        });
        assert!(missing.is_empty(), "no glyph for {missing:?}");
    }
}
