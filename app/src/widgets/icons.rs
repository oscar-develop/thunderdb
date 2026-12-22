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

/// A magnifying glass.
pub const SEARCH: Icon = Icon {
    strokes: &[
        &[
            (16.5, 10.5),
            (15.7, 13.5),
            (13.5, 15.7),
            (10.5, 16.5),
            (7.5, 15.7),
            (5.3, 13.5),
            (4.5, 10.5),
            (5.3, 7.5),
            (7.5, 5.3),
            (10.5, 4.5),
            (13.5, 5.3),
            (15.7, 7.5),
            (16.5, 10.5),
        ],
        &[(15.0, 15.0), (20.0, 20.0)],
    ],
};
/// A tick.
pub const CHECK: Icon = Icon {
    strokes: &[&[(5.0, 12.5), (10.0, 17.5), (19.0, 7.0)]],
};
/// A folder.
pub const FOLDER: Icon = Icon {
    strokes: &[&[
        (3.0, 6.0),
        (9.0, 6.0),
        (11.0, 8.5),
        (21.0, 8.5),
        (21.0, 19.0),
        (3.0, 19.0),
        (3.0, 6.0),
    ]],
};
pub const FOLD_ALL: Icon = Icon {
    strokes: &[
        &[(6.5, 4.5), (12.0, 10.0), (17.5, 4.5)],
        &[(6.5, 19.5), (12.0, 14.0), (17.5, 19.5)],
    ],
};
pub const UNFOLD_ALL: Icon = Icon {
    strokes: &[
        &[(6.5, 9.5), (12.0, 4.0), (17.5, 9.5)],
        &[(6.5, 14.5), (12.0, 20.0), (17.5, 14.5)],
    ],
};
/// Opens outside.
pub const EXTERNAL: Icon = Icon {
    strokes: &[
        &[(13.0, 4.0), (20.0, 4.0), (20.0, 11.0)],
        &[(20.0, 4.0), (11.0, 13.0)],
        &[
            (17.0, 14.0),
            (17.0, 20.0),
            (4.0, 20.0),
            (4.0, 7.0),
            (10.0, 7.0),
        ],
    ],
};
/// A sun: the appearance.
pub const SUN: Icon = Icon {
    strokes: &[
        &[
            (16.2, 12.0),
            (15.9, 13.6),
            (15.0, 15.0),
            (13.6, 15.9),
            (12.0, 16.2),
            (10.4, 15.9),
            (9.0, 15.0),
            (8.1, 13.6),
            (7.8, 12.0),
            (8.1, 10.4),
            (9.0, 9.0),
            (10.4, 8.1),
            (12.0, 7.8),
            (13.6, 8.1),
            (15.0, 9.0),
            (15.9, 10.4),
            (16.2, 12.0),
        ],
        &[(19.2, 12.0), (21.6, 12.0)],
        &[(17.1, 17.1), (18.8, 18.8)],
        &[(12.0, 19.2), (12.0, 21.6)],
        &[(6.9, 17.1), (5.2, 18.8)],
        &[(4.8, 12.0), (2.4, 12.0)],
        &[(6.9, 6.9), (5.2, 5.2)],
        &[(12.0, 4.8), (12.0, 2.4)],
        &[(17.1, 6.9), (18.8, 5.2)],
    ],
};
/// An i in a circle.
pub const INFO: Icon = Icon {
    strokes: &[
        &[
            (21.0, 12.0),
            (20.7, 14.3),
            (19.8, 16.5),
            (18.4, 18.4),
            (16.5, 19.8),
            (14.3, 20.7),
            (12.0, 21.0),
            (9.7, 20.7),
            (7.5, 19.8),
            (5.6, 18.4),
            (4.2, 16.5),
            (3.3, 14.3),
            (3.0, 12.0),
            (3.3, 9.7),
            (4.2, 7.5),
            (5.6, 5.6),
            (7.5, 4.2),
            (9.7, 3.3),
            (12.0, 3.0),
            (14.3, 3.3),
            (16.5, 4.2),
            (18.4, 5.6),
            (19.8, 7.5),
            (20.7, 9.7),
            (21.0, 12.0),
        ],
        &[(12.0, 11.0), (12.0, 16.5)],
        &[(12.0, 7.3), (12.0, 8.1)],
    ],
};
/// A circular arrow.
pub const REFRESH: Icon = Icon {
    strokes: &[
        &[
            (15.8, 5.5),
            (18.6, 8.4),
            (19.5, 12.3),
            (18.3, 16.1),
            (15.3, 18.7),
            (11.3, 19.5),
            (7.6, 18.1),
            (5.1, 14.9),
            (4.6, 11.0),
            (6.2, 7.3),
            (9.4, 5.0),
        ],
        &[(19.5, 4.0), (15.8, 5.5), (17.5, 9.0)],
    ],
};
/// A prompt in a window.
pub const TERMINAL: Icon = Icon {
    strokes: &[
        &[
            (3.0, 5.0),
            (21.0, 5.0),
            (21.0, 19.0),
            (3.0, 19.0),
            (3.0, 5.0),
        ],
        &[(7.0, 9.0), (10.0, 12.0), (7.0, 15.0)],
        &[(12.0, 15.0), (17.0, 15.0)],
    ],
};
/// A cylinder: a database.
pub const DATABASE: Icon = Icon {
    strokes: &[
        &[
            (5.0, 6.5),
            (6.5, 4.8),
            (12.0, 4.0),
            (17.5, 4.8),
            (19.0, 6.5),
            (17.5, 8.2),
            (12.0, 9.0),
            (6.5, 8.2),
            (5.0, 6.5),
            (5.0, 17.5),
            (6.5, 19.2),
            (12.0, 20.0),
            (17.5, 19.2),
            (19.0, 17.5),
            (19.0, 6.5),
        ],
        &[
            (5.0, 12.0),
            (6.5, 13.7),
            (12.0, 14.5),
            (17.5, 13.7),
            (19.0, 12.0),
        ],
    ],
};
/// A triangle: run.
pub const PLAY: Icon = Icon {
    strokes: &[&[
        (7.5, 5.0),
        (18.5, 12.0),
        (7.5, 19.0),
        (7.5, 5.0),
        (18.5, 12.0),
    ]],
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
/// A question mark in a circle: the help.
pub const HELP: Icon = Icon {
    strokes: &[
        &[
            (21.0, 12.0),
            (20.7, 14.3),
            (19.8, 16.5),
            (18.4, 18.4),
            (16.5, 19.8),
            (14.3, 20.7),
            (12.0, 21.0),
            (9.7, 20.7),
            (7.5, 19.8),
            (5.6, 18.4),
            (4.2, 16.5),
            (3.3, 14.3),
            (3.0, 12.0),
            (3.3, 9.7),
            (4.2, 7.5),
            (5.6, 5.6),
            (7.5, 4.2),
            (9.7, 3.3),
            (12.0, 3.0),
            (14.3, 3.3),
            (16.5, 4.2),
            (18.4, 5.6),
            (19.8, 7.5),
            (20.7, 9.7),
            (21.0, 12.0),
        ],
        &[
            (9.2, 9.6),
            (9.6, 8.2),
            (10.7, 7.3),
            (12.1, 7.0),
            (13.6, 7.4),
            (14.6, 8.4),
            (14.7, 9.8),
            (14.0, 11.0),
            (12.6, 12.0),
            (12.0, 13.0),
            (12.0, 14.0),
        ],
        &[(12.0, 16.4), (12.0, 17.2)],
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
        ui.painter().rect_filled(rect, 6.0, p.hover);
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
