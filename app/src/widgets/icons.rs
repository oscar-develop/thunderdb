//! Vector icons drawn with strokes: sharp at any scale and without a separate font.

use eframe::egui::{Color32, Painter, Rect, Response, Role, Sense, Stroke, Ui, WidgetInfo, vec2};
use thunderdb_core::module::Icon;

use crate::theme::palette;

pub const PLUS: Icon = Icon {
    strokes: &[&[(12.0, 5.0), (12.0, 19.0)], &[(5.0, 12.0), (19.0, 12.0)]],
};
pub const CLOSE: Icon = Icon {
    strokes: &[&[(6.5, 6.5), (17.5, 17.5)], &[(17.5, 6.5), (6.5, 17.5)]],
};
pub const CHEVRON_RIGHT: Icon = Icon {
    strokes: &[&[(9.0, 5.5), (15.5, 12.0), (9.0, 18.5)]],
};
pub const CHEVRON_DOWN: Icon = Icon {
    strokes: &[&[(5.5, 9.0), (12.0, 15.5), (18.5, 9.0)]],
};
pub const SORT_UP: Icon = Icon {
    strokes: &[
        &[(12.0, 19.0), (12.0, 5.0)],
        &[(6.5, 10.5), (12.0, 5.0), (17.5, 10.5)],
    ],
};
pub const SORT_DOWN: Icon = Icon {
    strokes: &[
        &[(12.0, 5.0), (12.0, 19.0)],
        &[(6.5, 13.5), (12.0, 19.0), (17.5, 13.5)],
    ],
};
pub const EDIT: Icon = Icon {
    strokes: &[
        &[
            (4.5, 19.5),
            (5.5, 15.0),
            (16.0, 4.5),
            (19.5, 8.0),
            (9.0, 18.5),
            (4.5, 19.5),
        ],
        &[(13.5, 7.0), (17.0, 10.5)],
    ],
};
pub const TRASH: Icon = Icon {
    strokes: &[
        &[(4.5, 7.0), (19.5, 7.0)],
        &[(9.0, 7.0), (9.0, 4.0), (15.0, 4.0), (15.0, 7.0)],
        &[(6.5, 7.0), (7.5, 20.0), (16.5, 20.0), (17.5, 7.0)],
    ],
};
/// Two sheets, one on top of the other.
pub const COPY: Icon = Icon {
    strokes: &[
        &[
            (8.5, 8.5),
            (19.5, 8.5),
            (19.5, 19.5),
            (8.5, 19.5),
            (8.5, 8.5),
        ],
        &[
            (15.5, 8.5),
            (15.5, 4.5),
            (4.5, 4.5),
            (4.5, 15.5),
            (8.5, 15.5),
        ],
    ],
};
/// A sheet with a plus: another one like it.
pub const CLONE: Icon = Icon {
    strokes: &[
        &[
            (5.5, 4.5),
            (15.0, 4.5),
            (18.5, 8.0),
            (18.5, 19.5),
            (5.5, 19.5),
            (5.5, 4.5),
        ],
        &[(12.0, 9.0), (12.0, 15.0)],
        &[(9.0, 12.0), (15.0, 12.0)],
    ],
};
pub const PIN: Icon = Icon {
    strokes: &[
        &[(7.5, 4.0), (16.5, 4.0)],
        &[
            (9.5, 4.0),
            (9.5, 10.0),
            (6.5, 14.0),
            (17.5, 14.0),
            (14.5, 10.0),
            (14.5, 4.0),
        ],
        &[(12.0, 14.0), (12.0, 20.5)],
    ],
};
pub const SLIDERS: Icon = Icon {
    strokes: &[
        &[(4.0, 8.0), (20.0, 8.0)],
        &[(4.0, 16.0), (20.0, 16.0)],
        &[(9.0, 5.0), (9.0, 11.0)],
        &[(15.0, 13.0), (15.0, 19.0)],
    ],
};

/// Four squares: every kind of connection together.
pub const ALL: Icon = Icon {
    strokes: &[
        &[
            (4.5, 4.5),
            (10.5, 4.5),
            (10.5, 10.5),
            (4.5, 10.5),
            (4.5, 4.5),
        ],
        &[
            (13.5, 4.5),
            (19.5, 4.5),
            (19.5, 10.5),
            (13.5, 10.5),
            (13.5, 4.5),
        ],
        &[
            (4.5, 13.5),
            (10.5, 13.5),
            (10.5, 19.5),
            (4.5, 19.5),
            (4.5, 13.5),
        ],
        &[
            (13.5, 13.5),
            (19.5, 13.5),
            (19.5, 19.5),
            (13.5, 19.5),
            (13.5, 13.5),
        ],
    ],
};

/// A grid: a table's rows.
pub const TABLE: Icon = Icon {
    strokes: &[
        &[
            (4.5, 5.5),
            (19.5, 5.5),
            (19.5, 18.5),
            (4.5, 18.5),
            (4.5, 5.5),
        ],
        &[(4.5, 10.0), (19.5, 10.0)],
        &[(4.5, 14.25), (19.5, 14.25)],
        &[(10.0, 10.0), (10.0, 18.5)],
    ],
};

/// The GitHub mark: the cat's head and its tail.
pub const GITHUB: Icon = Icon {
    strokes: &[
        &[
            (15.0, 22.0),
            (15.0, 18.0),
            (14.8, 16.2),
            (14.0, 14.5),
            (17.0, 14.3),
            (19.2, 12.6),
            (20.0, 9.0),
            (19.8, 7.0),
            (19.0, 5.5),
            (19.3, 3.8),
            (19.0, 2.0),
            (16.0, 3.5),
            (12.0, 3.1),
            (8.0, 3.5),
            (5.0, 2.0),
            (4.7, 3.8),
            (5.0, 5.5),
            (4.2, 7.2),
            (4.0, 9.0),
            (4.8, 12.6),
            (7.0, 14.3),
            (10.0, 14.5),
            (9.4, 15.3),
            (9.1, 16.3),
            (9.0, 18.0),
            (9.0, 22.0),
        ],
        &[
            (9.0, 18.0),
            (6.5, 18.8),
            (4.5, 18.3),
            (3.5, 16.8),
            (2.0, 16.0),
        ],
    ],
};

pub fn paint(painter: &Painter, rect: Rect, icon: &Icon, color: Color32) {
    let scale = rect.width() / 24.0;
    let stroke = Stroke::new((1.7 * scale).max(1.2), color);
    for path in icon.strokes {
        let points = path
            .iter()
            .map(|(x, y)| rect.min + vec2(*x, *y) * scale)
            .collect();
        painter.line(points, stroke);
    }
}

/// A keyboard: the shortcuts.
pub const KEYBOARD: Icon = Icon {
    strokes: &[
        &[
            (2.5, 6.0),
            (21.5, 6.0),
            (21.5, 18.0),
            (2.5, 18.0),
            (2.5, 6.0),
        ],
        &[(6.0, 10.0), (7.0, 10.0)],
        &[(10.0, 10.0), (11.0, 10.0)],
        &[(14.0, 10.0), (15.0, 10.0)],
        &[(17.5, 10.0), (18.5, 10.0)],
        &[(7.0, 14.5), (17.0, 14.5)],
    ],
};

/// Square button with an icon. `label` is the accessible name and the tooltip.
pub fn icon_button(ui: &mut Ui, icon: &Icon, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let p = palette(ui);
    let active = response.hovered() || response.has_focus();
    if active {
        ui.painter().rect_filled(rect, 5.0, p.hover);
    }
    let color = if active { p.ink } else { p.muted };
    paint(ui.painter(), rect.shrink(4.5), icon, color);
    response.on_hover_text(label)
}

/// Star to pin or mark as favorite: filled with amber if `on`.
pub fn star(ui: &mut Ui, on: bool, label: &str) -> eframe::egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(eframe::egui::vec2(20.0, 20.0), eframe::egui::Sense::click());
    response.widget_info(|| {
        eframe::egui::WidgetInfo::labeled(eframe::egui::Role::Button, ui.is_enabled(), label)
    });
    let p = palette(ui);
    let color = if on {
        p.accent_ink
    } else if response.hovered() {
        p.ink
    } else {
        p.muted
    };
    let points: Vec<eframe::egui::Pos2> = (0..10)
        .map(|i| {
            let angle = std::f32::consts::PI * (i as f32 / 5.0) - std::f32::consts::FRAC_PI_2;
            let radius = if i % 2 == 0 { 7.0 } else { 3.0 };
            rect.center() + eframe::egui::vec2(angle.cos(), angle.sin()) * radius
        })
        .collect();
    let fill = if on {
        color
    } else {
        eframe::egui::Color32::TRANSPARENT
    };
    // The star isn't convex: it's filled with a triangle per point and the central pentagon.
    if on {
        let inner: Vec<_> = points.iter().copied().skip(1).step_by(2).collect();
        ui.painter().add(eframe::egui::Shape::convex_polygon(
            inner.clone(),
            fill,
            eframe::egui::Stroke::NONE,
        ));
        for i in 0..5 {
            let tip = points[i * 2];
            let left = points[(i * 2 + 9) % 10];
            let right = points[i * 2 + 1];
            ui.painter().add(eframe::egui::Shape::convex_polygon(
                vec![tip, right, left],
                fill,
                eframe::egui::Stroke::NONE,
            ));
        }
    }
    let mut outline = points;
    outline.push(outline[0]);
    ui.painter().add(eframe::egui::Shape::line(
        outline,
        eframe::egui::Stroke::new(1.2, color),
    ));
    response.on_hover_text(label)
}
