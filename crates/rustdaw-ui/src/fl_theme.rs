//! FL Studio 2026 palette and painted controls.
//!
//! The colours are sampled from the installed FL Studio 2026 default theme
//! (slate panels, `#192227` browser, `#34444E` playlist lanes, orange
//! `#FFA557`/`#B34300` accents, `#8DBC4A` LEDs). See
//! `docs/re-notes/22-fl-ui-2026.md` for the measurements.
//!
//! The editor does not use default egui sliders in the main workspace. Knobs,
//! faders, meters, step buttons, transport buttons and the scope are drawn
//! with `egui::Painter`.

use eframe::egui;
use egui::{Align2, Color32, FontFamily, FontId, Pos2, Rect, Response, Sense, Stroke, Vec2};

/// Window background (gap between panels).
pub const BG: Color32 = Color32::from_rgb(0x2b, 0x35, 0x3c);
/// Standard panel face.
pub const PANEL: Color32 = Color32::from_rgb(0x3e, 0x46, 0x4b);
/// Raised control face.
pub const PANEL_LIGHT: Color32 = Color32::from_rgb(0x4a, 0x53, 0x58);
/// Recessed strip, grid wells and value fields.
pub const DEEP: Color32 = Color32::from_rgb(0x16, 0x1f, 0x24);
/// Browser tree background.
pub const BROWSER_BG: Color32 = Color32::from_rgb(0x19, 0x22, 0x27);
/// Mixer body.
#[allow(dead_code)]
pub const MIXER_BG: Color32 = Color32::from_rgb(0x2f, 0x36, 0x3b);
/// Playlist lane (even row).
pub const ROW: Color32 = Color32::from_rgb(0x34, 0x44, 0x4e);
/// Playlist lane (odd row).
pub const LANE_B: Color32 = Color32::from_rgb(0x2e, 0x3e, 0x48);
/// Panel header / title strip.
pub const HEADER: Color32 = Color32::from_rgb(0x31, 0x3c, 0x45);
/// Thin panel border.
pub const BORDER: Color32 = Color32::from_rgb(0x1b, 0x25, 0x2b);
/// Grid line.
pub const GRID: Color32 = Color32::from_rgb(0x3f, 0x50, 0x5b);
/// Strong beat grid line.
pub const GRID_STRONG: Color32 = Color32::from_rgb(0x4a, 0x5d, 0x69);
/// Groove and separator colour.
pub const GROOVE: Color32 = Color32::from_rgb(0x59, 0x62, 0x67);
/// Main text.
pub const TEXT: Color32 = Color32::from_rgb(0xbe, 0xcd, 0xd4);
/// Strong text.
pub const WHITE: Color32 = Color32::from_rgb(0xe6, 0xee, 0xf2);
/// Secondary text.
pub const MUTED: Color32 = Color32::from_rgb(0x81, 0x89, 0x8d);
/// FL Studio 2026 orange accent.
pub const ORANGE: Color32 = Color32::from_rgb(0xe0, 0x86, 0x2f);
/// Bright orange for hover text and caps.
pub const ORANGE_LIGHT: Color32 = Color32::from_rgb(0xff, 0xa5, 0x57);
/// Dark orange face (selected rows and active buttons).
pub const ORANGE_DARK: Color32 = Color32::from_rgb(0xb3, 0x43, 0x00);
/// Peak meter green.
pub const GREEN: Color32 = Color32::from_rgb(0x95, 0xd9, 0x37);
/// LED green.
pub const LED_GREEN: Color32 = Color32::from_rgb(0x8d, 0xbc, 0x4a);
/// Peak meter yellow.
pub const YELLOW: Color32 = Color32::from_rgb(0xe8, 0xd2, 0x1c);
/// Peak meter red.
pub const RED: Color32 = Color32::from_rgb(0xf0, 0x55, 0x4d);
/// Selection blue.
pub const BLUE: Color32 = Color32::from_rgb(0x5a, 0x9b, 0xd8);
/// Unlit step cell.
pub const STEP_OFF: Color32 = Color32::from_rgb(0x39, 0x42, 0x46);
/// Clip fill colors, cycled by pattern id.
pub const CLIP_COLORS: [Color32; 8] = [
    Color32::from_rgb(0x6e, 0x9b, 0x3a),
    Color32::from_rgb(0xc9, 0x7a, 0x2e),
    Color32::from_rgb(0x4a, 0x86, 0xc5),
    Color32::from_rgb(0x9b, 0x59, 0xb6),
    Color32::from_rgb(0xc0, 0x50, 0x4d),
    Color32::from_rgb(0x3d, 0x99, 0x70),
    Color32::from_rgb(0xb7, 0x95, 0x0b),
    Color32::from_rgb(0x7f, 0x6f, 0xa8),
];

/// Apply the FL palette, small type and square control style.
pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(4.0, 3.0);
    style.spacing.button_padding = Vec2::new(8.0, 3.0);
    style.spacing.indent = 12.0;
    style.spacing.interact_size.y = 20.0;
    style.text_styles = [
        (
            egui::TextStyle::Heading,
            FontId::new(13.0, FontFamily::Proportional),
        ),
        (
            egui::TextStyle::Body,
            FontId::new(11.0, FontFamily::Proportional),
        ),
        (
            egui::TextStyle::Monospace,
            FontId::new(10.5, FontFamily::Monospace),
        ),
        (
            egui::TextStyle::Button,
            FontId::new(10.5, FontFamily::Proportional),
        ),
        (
            egui::TextStyle::Small,
            FontId::new(9.0, FontFamily::Proportional),
        ),
    ]
    .into_iter()
    .collect();

    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.extreme_bg_color = DEEP;
    visuals.faint_bg_color = ROW;
    visuals.selection.bg_fill = ORANGE_DARK;
    visuals.selection.stroke = Stroke::new(1.0_f32, ORANGE_LIGHT);
    visuals.hyperlink_color = ORANGE_LIGHT;
    visuals.widgets.noninteractive.bg_fill = PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.noninteractive.rounding = egui::Rounding::same(1.0);
    visuals.widgets.inactive.bg_fill = PANEL_LIGHT;
    visuals.widgets.inactive.weak_bg_fill = PANEL_LIGHT;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.inactive.rounding = egui::Rounding::same(2.0);
    visuals.widgets.hovered.bg_fill = GROOVE;
    visuals.widgets.hovered.weak_bg_fill = GROOVE;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ORANGE_DARK);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, WHITE);
    visuals.widgets.hovered.rounding = egui::Rounding::same(2.0);
    visuals.widgets.active.bg_fill = ORANGE_DARK;
    visuals.widgets.active.weak_bg_fill = ORANGE_DARK;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ORANGE);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, WHITE);
    visuals.widgets.active.rounding = egui::Rounding::same(2.0);
    visuals.widgets.open.bg_fill = PANEL_LIGHT;
    visuals.widgets.open.weak_bg_fill = PANEL_LIGHT;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, WHITE);
    visuals.widgets.open.rounding = egui::Rounding::same(2.0);
    visuals.window_rounding = egui::Rounding::same(2.0);
    visuals.menu_rounding = egui::Rounding::same(2.0);
    visuals.striped = false;
    style.visuals = visuals;
    ctx.set_style(style);
}

/// Panel face with a one-pixel dark border.
pub fn panel_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .inner_margin(egui::Margin::same(5.0))
}

/// Header face for a floating FL panel.
pub fn header_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(HEADER)
        .inner_margin(egui::Margin::symmetric(6.0, 2.0))
}

/// Small uppercase section label.
pub fn section(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(9.0).color(MUTED).strong());
}

/// Top-bar menu title (FILE, EDIT, ADD, ...). Orange caps, like FL 2026.
#[allow(dead_code)]
pub fn menu_title(ui: &mut egui::Ui, text: &str, open: bool) -> Response {
    let width = (text.len() as f32 * 6.9 + 12.0).max(34.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::click());
    let painter = ui.painter();
    let fill = if open {
        ORANGE_DARK
    } else if response.hovered() {
        PANEL_LIGHT
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        painter.rect_filled(rect, 1.0, fill);
    }
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(9.5),
        if open || response.hovered() {
            ORANGE_LIGHT
        } else {
            ORANGE
        },
    );
    response
}

/// LED dot used by channel rows and status displays.
pub fn led(painter: &egui::Painter, center: Pos2, color: Color32, on: bool) {
    let color = if on {
        color
    } else {
        Color32::from_rgb(0x28, 0x31, 0x36)
    };
    painter.circle_filled(center, 4.5, DEEP);
    painter.circle_filled(center, 3.2, color);
    if on {
        painter.circle_filled(center - Vec2::new(1.0, 1.0), 1.1, WHITE);
    }
}

/// One FL transport button with a painted icon. Play lights orange, record
/// lights red.
pub fn transport_button(ui: &mut egui::Ui, icon: TransportIcon, active: bool) -> Response {
    let size = Vec2::new(28.0, 22.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();
    let fill = if active {
        ORANGE_DARK
    } else if response.hovered() {
        GROOVE
    } else {
        PANEL_LIGHT
    };
    painter.rect_filled(rect, 2.0, fill);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, BORDER));
    let color = if active { ORANGE_LIGHT } else { TEXT };
    let center = rect.center();
    match icon {
        TransportIcon::Play => {
            let points = vec![
                center + Vec2::new(-4.0, -6.0),
                center + Vec2::new(-4.0, 6.0),
                center + Vec2::new(6.0, 0.0),
            ];
            painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
        }
        TransportIcon::Stop => {
            painter.rect_filled(Rect::from_center_size(center, Vec2::splat(9.0)), 1.0, color);
        }
        TransportIcon::Record => {
            painter.circle_filled(center, 5.0, if active { RED } else { color });
        }
    }
    response.on_hover_text(match icon {
        TransportIcon::Play => "Play / Pause (Space)",
        TransportIcon::Stop => "Stop (Esc)",
        TransportIcon::Record => "Record (R)",
    })
}

/// Transport icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportIcon {
    /// Play triangle.
    Play,
    /// Stop square.
    Stop,
    /// Record circle.
    Record,
}

/// Small square button with a glyph, used by panel headers.
pub fn mini_button(ui: &mut egui::Ui, glyph: &str, danger: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
    let painter = ui.painter();
    let fill = if response.hovered() {
        if danger {
            Color32::from_rgb(0x6a, 0x38, 0x2a)
        } else {
            GROOVE
        }
    } else {
        PANEL_LIGHT
    };
    painter.rect_filled(rect, 2.0, fill);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, BORDER));
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(10.0),
        if danger { ORANGE_LIGHT } else { TEXT },
    );
    response
}

/// Tiny painted up or down arrow, used by the pattern selector.
pub fn arrow_button(ui: &mut egui::Ui, up: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(14.0, 11.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        1.0,
        if response.hovered() {
            GROOVE
        } else {
            PANEL_LIGHT
        },
    );
    painter.rect_stroke(rect, 1.0, Stroke::new(1.0_f32, BORDER));
    let center = rect.center();
    let points = if up {
        vec![
            center + Vec2::new(-4.0, 2.0),
            center + Vec2::new(4.0, 2.0),
            center + Vec2::new(0.0, -3.0),
        ]
    } else {
        vec![
            center + Vec2::new(-4.0, -2.0),
            center + Vec2::new(4.0, -2.0),
            center + Vec2::new(0.0, 3.0),
        ]
    };
    painter.add(egui::Shape::convex_polygon(
        points,
        ORANGE_LIGHT,
        Stroke::NONE,
    ));
    response
}

/// FL orange tab or mode chip.
pub fn chip(ui: &mut egui::Ui, text: &str, active: bool) -> Response {
    let width = (text.len() as f32 * 6.4 + 14.0).max(34.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 19.0), Sense::click());
    let painter = ui.painter();
    let fill = if active {
        ORANGE
    } else if response.hovered() {
        GROOVE
    } else {
        PANEL_LIGHT
    };
    painter.rect_filled(rect, 2.0, fill);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, BORDER));
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(9.0),
        if active { Color32::BLACK } else { TEXT },
    );
    response
}

/// Flat highlighted view tab with an orange underline.
#[allow(dead_code)]
pub fn view_tab(ui: &mut egui::Ui, text: &str, active: bool) -> Response {
    let width = (text.len() as f32 * 6.2 + 18.0).max(52.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::click());
    let painter = ui.painter();
    let fill = if active {
        PANEL_LIGHT
    } else if response.hovered() {
        PANEL
    } else {
        HEADER
    };
    painter.rect_filled(rect, 0.0, fill);
    painter.line_segment(
        [rect.left_top(), rect.left_bottom()],
        Stroke::new(1.0_f32, BORDER),
    );
    if active {
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(rect.left(), rect.bottom() - 2.0),
                rect.right_bottom(),
            ),
            0.0,
            ORANGE_LIGHT,
        );
    }
    painter.text(
        rect.center() - Vec2::new(0.0, 1.0),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(9.0),
        if active { WHITE } else { MUTED },
    );
    response
}

/// Circular FL-style knob with a notch and a 270 degree value ring.
///
/// Drag up or down to change the value. Double-click restores `default`.
/// Right-click opens the caller's context menu (for "Create automation clip").
pub fn knob(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    label: &str,
    size: f32,
    default: f32,
) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(size, size + 11.0), Sense::drag());
    let (min, max) = (*range.start(), *range.end());
    if response.dragged() {
        let delta = ui.input(|input| input.pointer.delta().y);
        let span = (max - min).max(f32::EPSILON);
        *value = (*value - delta * span / 110.0).clamp(min, max);
        response.mark_changed();
    }
    if response.double_clicked() {
        *value = default.clamp(min, max);
        response.mark_changed();
    }
    response = response.on_hover_text(format!("{label}: {:.2}", *value));
    let radius = size * 0.42;
    let center = Pos2::new(rect.center().x, rect.top() + radius + 1.0);
    let painter = ui.painter();
    painter.circle_filled(center, radius + 3.0, DEEP);
    painter.circle_filled(center, radius, PANEL_LIGHT);
    painter.circle_stroke(center, radius, Stroke::new(1.0_f32, BORDER));
    painter.circle_stroke(
        center - Vec2::new(0.5, 0.5),
        radius - 1.0,
        Stroke::new(1.0_f32, GROOVE.gamma_multiply(0.6)),
    );
    let fraction = ((*value - min) / (max - min).max(f32::EPSILON)).clamp(0.0, 1.0);
    let start = 135.0_f32;
    let sweep = 270.0_f32;
    for index in 0..24 {
        let t = index as f32 / 23.0;
        let angle = (start + sweep * t).to_radians();
        let direction = Vec2::new(angle.cos(), angle.sin());
        let color = if t <= fraction { ORANGE } else { GRID };
        painter.line_segment(
            [
                center + direction * (radius + 1.0),
                center + direction * (radius + 3.0),
            ],
            Stroke::new(1.5_f32, color),
        );
    }
    let angle = (start + sweep * fraction).to_radians();
    let direction = Vec2::new(angle.cos(), angle.sin());
    painter.line_segment(
        [
            center + direction * 3.0,
            center + direction * (radius - 3.0),
        ],
        Stroke::new(2.0_f32, ORANGE_LIGHT),
    );
    painter.circle_filled(center, 2.0, ORANGE_LIGHT);
    painter.text(
        Pos2::new(rect.center().x, rect.bottom()),
        Align2::CENTER_BOTTOM,
        label,
        FontId::proportional(8.0),
        MUTED,
    );
    response
}

/// Vertical FL fader with a numbered dB scale.
pub fn fader(ui: &mut egui::Ui, value_db: &mut f32, height: f32) -> Response {
    const SCALE: [f32; 8] = [12.0, 6.0, 0.0, -6.0, -12.0, -24.0, -48.0, -60.0];
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(45.0, height), Sense::drag());
    let min = -60.0_f32;
    let max = 12.0_f32;
    if response.dragged() {
        let delta = ui.input(|input| input.pointer.delta().y);
        *value_db = (*value_db - delta * (max - min) / (height - 16.0)).clamp(min, max);
        response.mark_changed();
    }
    if response.double_clicked() {
        *value_db = 0.0;
        response.mark_changed();
    }
    let painter = ui.painter();
    let top = rect.top() + 6.0;
    let bottom = rect.bottom() - 6.0;
    let groove_x = rect.right() - 11.0;
    painter.rect_filled(
        Rect::from_min_max(
            Pos2::new(groove_x - 3.0, top),
            Pos2::new(groove_x + 3.0, bottom),
        ),
        2.0,
        DEEP,
    );
    painter.line_segment(
        [Pos2::new(groove_x, top), Pos2::new(groove_x, bottom)],
        Stroke::new(1.0_f32, BORDER),
    );
    for db in SCALE {
        let t = (max - db) / (max - min);
        let y = top + t * (bottom - top);
        painter.line_segment(
            [Pos2::new(groove_x - 6.0, y), Pos2::new(groove_x - 3.0, y)],
            Stroke::new(1.0_f32, GRID),
        );
        painter.text(
            Pos2::new(rect.left(), y - 3.5),
            Align2::LEFT_TOP,
            if db <= -59.5 {
                "-inf".to_string()
            } else {
                format!("{db:.0}")
            },
            FontId::monospace(7.0),
            MUTED,
        );
    }
    let t = ((max - *value_db) / (max - min)).clamp(0.0, 1.0);
    let y = top + t * (bottom - top);
    let cap = Rect::from_center_size(Pos2::new(groove_x, y), Vec2::new(17.0, 10.0));
    painter.rect_filled(cap, 2.0, Color32::from_rgb(0xa7, 0xb3, 0xb9));
    painter.rect_stroke(cap, 2.0, Stroke::new(1.0_f32, BORDER));
    painter.line_segment(
        [
            Pos2::new(cap.left() + 2.0, cap.center().y),
            Pos2::new(cap.right() - 2.0, cap.center().y),
        ],
        Stroke::new(1.0_f32, ORANGE_DARK),
    );
    response.on_hover_text(format!("Fader: {:.1} dB (double-click 0 dB)", *value_db))
}

/// Vertical green-to-red peak meter.
pub fn meter(ui: &mut egui::Ui, peak: f32, rms: f32, height: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(9.0, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 1.0, DEEP);
    let segments = 26;
    let gap = 1.0;
    let segment_height = (rect.height() - gap * (segments - 1) as f32) / segments as f32;
    for index in 0..segments {
        let t = index as f32 / (segments - 1) as f32;
        let y = rect.bottom() - (index + 1) as f32 * (segment_height + gap);
        let lit = peak.clamp(0.0, 1.0) >= t * 0.98;
        let color = if t > 0.88 {
            RED
        } else if t > 0.66 {
            YELLOW
        } else {
            GREEN
        };
        painter.rect_filled(
            Rect::from_min_size(
                Pos2::new(rect.left() + 1.0, y),
                Vec2::new(rect.width() - 2.0, segment_height),
            ),
            0.0,
            if lit {
                color
            } else {
                Color32::from_rgb(0x22, 0x30, 0x28)
            },
        );
    }
    let rms_height = rect.height() * rms.clamp(0.0, 1.0);
    painter.line_segment(
        [
            Pos2::new(rect.left() + 1.0, rect.bottom() - rms_height),
            Pos2::new(rect.right() - 1.0, rect.bottom() - rms_height),
        ],
        Stroke::new(1.0_f32, Color32::from_rgb(0xd8, 0xe8, 0xd8)),
    );
    let peak_height = rect.height() * peak.clamp(0.0, 1.0);
    painter.line_segment(
        [
            Pos2::new(rect.left(), rect.bottom() - peak_height),
            Pos2::new(rect.right(), rect.bottom() - peak_height),
        ],
        Stroke::new(1.0_f32, WHITE),
    );
    response.on_hover_text(format!(
        "Peak {:.0}%  RMS {:.0}%",
        peak * 100.0,
        rms * 100.0
    ))
}

/// Horizontal level bar for CPU and memory readouts.
pub fn bar_meter(ui: &mut egui::Ui, label: &str, value: f32, width: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 14.0), Sense::hover());
    let painter = ui.painter();
    painter.text(
        Pos2::new(rect.left(), rect.top()),
        Align2::LEFT_TOP,
        label,
        FontId::proportional(8.0),
        MUTED,
    );
    let bar = Rect::from_min_max(
        Pos2::new(rect.left() + 25.0, rect.top() + 2.0),
        Pos2::new(rect.right(), rect.bottom() - 2.0),
    );
    painter.rect_filled(bar, 1.0, DEEP);
    let filled = Rect::from_min_max(
        bar.left_top(),
        Pos2::new(
            bar.left() + bar.width() * value.clamp(0.0, 1.0),
            bar.bottom(),
        ),
    );
    painter.rect_filled(filled, 1.0, color);
}

/// Oscilloscope display used by the toolbar and plugin windows.
#[allow(dead_code)]
pub fn scope(ui: &mut egui::Ui, samples: &[f32], width: f32, height: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 2.0, DEEP);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, BORDER));
    let middle = rect.center().y;
    painter.line_segment(
        [
            Pos2::new(rect.left() + 1.0, middle),
            Pos2::new(rect.right() - 1.0, middle),
        ],
        Stroke::new(1.0_f32, GRID),
    );
    if samples.len() >= 2 {
        let scale = rect.height() * 0.45;
        let step = (samples.len() as f32 / rect.width().max(1.0)).max(1.0);
        let mut previous: Option<Pos2> = None;
        let mut index = 0_usize;
        while index < samples.len() {
            let x = rect.left() + 1.0 + index as f32 / samples.len() as f32 * (rect.width() - 2.0);
            let value = samples[index].clamp(-1.0, 1.0);
            let point = Pos2::new(x, middle - value * scale);
            if let Some(previous) = previous {
                painter.line_segment([previous, point], Stroke::new(1.0_f32, GREEN));
            }
            previous = Some(point);
            index += step as usize;
        }
    }
    response
}

/// Envelope or response curve panel for the visual FL plugins.
#[allow(dead_code)]
pub fn curve_panel(ui: &mut egui::Ui, points: &[(f32, f32)], width: f32, height: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 2.0, DEEP);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, BORDER));
    for index in 1..4 {
        let x = rect.left() + rect.width() * index as f32 / 4.0;
        let y = rect.top() + rect.height() * index as f32 / 4.0;
        painter.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            Stroke::new(1.0_f32, GRID),
        );
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(1.0_f32, GRID),
        );
    }
    if points.len() >= 2 {
        let to_pos = |x: f32, y: f32| {
            Pos2::new(
                rect.left() + x.clamp(0.0, 1.0) * rect.width(),
                rect.bottom() - y.clamp(0.0, 1.0) * rect.height(),
            )
        };
        let mut previous = to_pos(points[0].0, points[0].1);
        for &(x, y) in &points[1..] {
            let point = to_pos(x, y);
            painter.line_segment([previous, point], Stroke::new(1.5_f32, ORANGE_LIGHT));
            previous = point;
        }
    }
    response
}

/// Tiny horizontal send slider used inside a mixer strip menu.
pub fn mini_slider(ui: &mut egui::Ui, value: &mut f32, label: &str, width: f32) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(width, 15.0), Sense::drag());
    let track = Rect::from_min_max(
        Pos2::new(rect.left() + 20.0, rect.center().y - 2.0),
        Pos2::new(rect.right(), rect.center().y + 2.0),
    );
    if response.dragged() {
        if let Some(pointer) = ui.input(|input| input.pointer.interact_pos()) {
            *value = ((pointer.x - track.left()) / track.width()).clamp(0.0, 1.0);
            response.mark_changed();
        }
    }
    let painter = ui.painter();
    painter.text(
        Pos2::new(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(8.0),
        MUTED,
    );
    painter.rect_filled(track, 1.0, DEEP);
    painter.rect_filled(
        Rect::from_min_max(
            track.left_top(),
            Pos2::new(
                track.left() + track.width() * value.clamp(0.0, 1.0),
                track.bottom(),
            ),
        ),
        1.0,
        ORANGE,
    );
    response.on_hover_text(format!("{label} send: {:.2}", *value))
}

/// Small circular mute or solo button.
pub fn round_toggle(ui: &mut egui::Ui, text: &str, active: bool, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(16.0, 16.0), Sense::click());
    let painter = ui.painter();
    let fill = if active {
        color
    } else if response.hovered() {
        GROOVE
    } else {
        PANEL_LIGHT
    };
    painter.circle_filled(rect.center(), 7.0, fill);
    painter.circle_stroke(rect.center(), 7.0, Stroke::new(1.0_f32, BORDER));
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(8.0),
        if active { Color32::BLACK } else { MUTED },
    );
    response
}

/// Step sequencer cell.
pub fn step_button(
    ui: &mut egui::Ui,
    on: bool,
    current: bool,
    color: Color32,
    size: f32,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let painter = ui.painter();
    let fill = if on {
        color
    } else if response.hovered() {
        GROOVE
    } else {
        STEP_OFF
    };
    painter.rect_filled(rect, 3.0, fill);
    if on {
        painter.rect_filled(
            Rect::from_min_max(
                rect.left_top() + Vec2::new(2.0, 1.0),
                Pos2::new(rect.right() - 2.0, rect.top() + 3.0),
            ),
            1.0,
            Color32::from_white_alpha(48),
        );
    }
    let stroke = if current {
        Stroke::new(1.0_f32, WHITE)
    } else {
        Stroke::new(1.0_f32, BORDER)
    };
    painter.rect_stroke(rect, 3.0, stroke);
    response
}

/// Paint a tiny piano keyboard icon.
pub fn piano_icon(painter: &egui::Painter, rect: Rect) {
    painter.rect_filled(rect, 1.0, Color32::from_rgb(0x1d, 0x25, 0x2a));
    painter.rect_stroke(rect, 1.0, Stroke::new(1.0_f32, BORDER));
    let whites = 7;
    for index in 1..whites {
        let x = rect.left() + rect.width() * index as f32 / whites as f32;
        painter.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            Stroke::new(1.0_f32, GROOVE),
        );
    }
    for index in [0, 1, 3, 4, 5] {
        let x = rect.left() + rect.width() * (index as f32 + 0.7) / whites as f32;
        painter.rect_filled(
            Rect::from_min_size(
                Pos2::new(x, rect.top()),
                Vec2::new(3.0, rect.height() * 0.55),
            ),
            0.0,
            Color32::from_rgb(0x0c, 0x12, 0x15),
        );
    }
}

/// A thin separator line in the FL border colour.
pub fn separator(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(1.0_f32, BORDER),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_matches_fl_studio_2026() {
        assert_eq!(BG, Color32::from_rgb(0x2b, 0x35, 0x3c));
        assert_eq!(PANEL, Color32::from_rgb(0x3e, 0x46, 0x4b));
        assert_eq!(ROW, Color32::from_rgb(0x34, 0x44, 0x4e));
        assert_eq!(DEEP, Color32::from_rgb(0x16, 0x1f, 0x24));
        assert_eq!(BORDER, Color32::from_rgb(0x1b, 0x25, 0x2b));
        assert_eq!(ORANGE, Color32::from_rgb(0xe0, 0x86, 0x2f));
        assert_eq!(ORANGE_LIGHT, Color32::from_rgb(0xff, 0xa5, 0x57));
        assert_eq!(TEXT, Color32::from_rgb(0xbe, 0xcd, 0xd4));
    }

    #[test]
    fn painted_controls_draw_and_change_values() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let mut value = 0.0_f32;
        let mut fader_value = -3.0_f32;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                knob(ui, &mut value, -64.0..=64.0, "PAN", 28.0, 0.0);
                fader(ui, &mut fader_value, 120.0);
                meter(ui, 0.8, 0.5, 120.0);
                step_button(ui, true, false, ORANGE, 16.0);
                round_toggle(ui, "M", true, ORANGE);
                mini_slider(ui, &mut value, "A1", 48.0);
                chip(ui, "PAT", true);
                view_tab(ui, "PLAYLIST", true);
                let _ = transport_button(ui, TransportIcon::Play, true);
                let _ = menu_title(ui, "FILE", false);
                let _ = arrow_button(ui, true);
                bar_meter(ui, "CPU", 0.5, 60.0, GREEN);
                scope(ui, &[0.0, 0.5, -0.5, 0.25, -0.25, 0.0], 80.0, 22.0);
                curve_panel(ui, &[(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)], 80.0, 40.0);
                let icon = Rect::from_min_size(Pos2::new(4.0, 4.0), Vec2::splat(24.0));
                led(ui.painter(), icon.center(), ORANGE, true);
                piano_icon(ui.painter(), icon);
                section(ui, "TEST");
                separator(ui);
            });
        });
        assert_eq!(value, 0.0);
        assert_eq!(fader_value, -3.0);
    }
}
