//! Studio palette, control geometry, CJK typography and vector icons.

use std::path::Path;

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Id, Pos2, Rect, Stroke, TextStyle, Vec2};

// Dimensions are in logical points. Inset controls share the same curvature center.
pub const RADIUS: u8 = 6;
pub const INNER_RADIUS: u8 = RADIUS - 2;
pub const SURFACE_RADIUS: u8 = RADIUS + 4;
pub const CONTROL_H: f32 = 28.0;
pub const GAP: f32 = 6.0;
pub const PANEL_INSET: i8 = 12;
pub const PANEL_TOP: i8 = 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeMode {
    #[default]
    LuminousGlass,
    GlacierLight,
}

impl ThemeMode {
    pub fn toggle(self) -> Self {
        match self {
            ThemeMode::LuminousGlass => ThemeMode::GlacierLight,
            ThemeMode::GlacierLight => ThemeMode::LuminousGlass,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::LuminousGlass => "深色工作台",
            ThemeMode::GlacierLight => "浅色工作台",
        }
    }
}

/// Complete semantic color palette for a Liquid Glass theme mode.
#[derive(Clone, Copy, Debug)]
pub struct ThemePalette {
    pub canvas_top: Color32,
    pub canvas_bottom: Color32,
    pub chrome_bg: Color32,
    pub panel_bg: Color32,
    pub window_bg: Color32,
    pub glass_capsule_bg: Color32,
    pub glass_well_bg: Color32,
    pub glass_card_bg: Color32,
    pub glass_card_hover: Color32,
    pub glass_active_pill: Color32,
    pub glass_border: Color32,
    pub glass_border_strong: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_glass: Color32,
    pub accent_border: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub text_disabled: Color32,
    pub track_base: Color32,
    pub track_disabled: Color32,
    pub thumb_fill: Color32,
    pub thumb_ring: Color32,
    pub histogram_bg: Color32,
    pub badge_new_bg: Color32,
    pub badge_new_fg: Color32,
    pub badge_beta_bg: Color32,
    pub badge_beta_fg: Color32,
    pub status_ok: Color32,
    pub status_warn: Color32,
    pub status_err: Color32,
}

#[inline]
pub fn palette(mode: ThemeMode) -> ThemePalette {
    match mode {
        ThemeMode::LuminousGlass => ThemePalette {
            canvas_top: Color32::from_rgb(17, 17, 17),
            canvas_bottom: Color32::from_rgb(16, 16, 16),
            chrome_bg: Color32::from_rgb(25, 25, 25),
            panel_bg: Color32::from_rgb(28, 28, 29),
            window_bg: Color32::from_rgb(36, 36, 37),
            glass_capsule_bg: Color32::from_rgba_unmultiplied(35, 35, 36, 245),
            glass_well_bg: Color32::from_rgb(20, 20, 21),
            glass_card_bg: Color32::from_rgb(41, 41, 43),
            glass_card_hover: Color32::from_rgb(53, 53, 55),
            glass_active_pill: Color32::from_rgb(64, 64, 67),
            glass_border: Color32::from_rgb(48, 48, 50),
            glass_border_strong: Color32::from_rgb(72, 72, 75),
            accent: Color32::from_rgb(33, 107, 209),
            accent_hover: Color32::from_rgb(155, 207, 255),
            accent_glass: Color32::from_rgb(48, 60, 72),
            accent_border: Color32::from_rgb(120, 181, 243),
            text_primary: Color32::from_rgb(245, 245, 246),
            text_secondary: Color32::from_rgb(209, 209, 212),
            text_muted: Color32::from_rgb(171, 171, 174),
            text_disabled: Color32::from_rgb(128, 128, 133),
            track_base: Color32::from_rgb(80, 80, 84),
            track_disabled: Color32::from_rgb(56, 56, 59),
            thumb_fill: Color32::from_rgb(248, 248, 249),
            thumb_ring: Color32::from_rgb(34, 34, 37),
            histogram_bg: Color32::from_rgb(19, 19, 20),
            badge_new_bg: Color32::from_rgb(50, 62, 72),
            badge_new_fg: Color32::from_rgb(174, 219, 255),
            badge_beta_bg: Color32::from_rgba_unmultiplied(178, 124, 42, 145),
            badge_beta_fg: Color32::from_rgb(255, 222, 150),
            status_ok: Color32::from_rgb(76, 220, 138),
            status_warn: Color32::from_rgb(250, 194, 88),
            status_err: Color32::from_rgb(250, 118, 108),
        },
        ThemeMode::GlacierLight => ThemePalette {
            canvas_top: Color32::from_rgb(232, 233, 235),
            canvas_bottom: Color32::from_rgb(227, 228, 230),
            chrome_bg: Color32::from_rgb(251, 251, 252),
            panel_bg: Color32::from_rgb(245, 245, 246),
            window_bg: Color32::from_rgb(255, 255, 255),
            glass_capsule_bg: Color32::from_rgba_unmultiplied(255, 255, 255, 245),
            glass_well_bg: Color32::from_rgb(233, 233, 236),
            glass_card_bg: Color32::from_rgb(255, 255, 255),
            glass_card_hover: Color32::from_rgb(226, 229, 233),
            glass_active_pill: Color32::from_rgb(255, 255, 255),
            glass_border: Color32::from_rgb(220, 221, 224),
            glass_border_strong: Color32::from_rgb(188, 192, 199),
            accent: Color32::from_rgb(31, 101, 198),
            accent_hover: Color32::from_rgb(24, 91, 156),
            accent_glass: Color32::from_rgb(225, 236, 250),
            accent_border: Color32::from_rgb(66, 136, 210),
            text_primary: Color32::from_rgb(28, 29, 32),
            text_secondary: Color32::from_rgb(68, 70, 77),
            text_muted: Color32::from_rgb(98, 101, 108),
            text_disabled: Color32::from_rgb(141, 144, 152),
            track_base: Color32::from_rgb(191, 194, 200),
            track_disabled: Color32::from_rgb(214, 216, 221),
            thumb_fill: Color32::from_rgb(255, 255, 255),
            thumb_ring: Color32::from_rgb(94, 99, 110),
            histogram_bg: Color32::from_rgb(231, 233, 236),
            badge_new_bg: Color32::from_rgb(225, 237, 250),
            badge_new_fg: Color32::from_rgb(36, 91, 152),
            badge_beta_bg: Color32::from_rgba_unmultiplied(230, 148, 24, 44),
            badge_beta_fg: Color32::from_rgb(168, 96, 10),
            status_ok: Color32::from_rgb(19, 128, 83),
            status_warn: Color32::from_rgb(159, 98, 9),
            status_err: Color32::from_rgb(197, 51, 55),
        },
    }
}

fn mode_key() -> Id {
    Id::new("lumaisle-liquid-glass-theme-mode")
}

/// Reads the active `ThemeMode` from the `egui::Context` (defaults to `LuminousGlass`).
pub fn mode(ctx: &egui::Context) -> ThemeMode {
    ctx.data(|d| d.get_temp::<ThemeMode>(mode_key())).unwrap_or(ThemeMode::LuminousGlass)
}

/// Convenience helper returning the active `ThemePalette` for the current `egui::Context`.
pub fn current(ctx: &egui::Context) -> ThemePalette {
    palette(mode(ctx))
}

// Semantic status constants kept for photo-overlay badges painted over dark photographic backdrops.
pub const ACCENT: Color32 = Color32::from_rgb(52, 162, 255);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(96, 194, 255);
pub const BADGE_BETA_FG: Color32 = Color32::from_rgb(255, 222, 150);
pub const STATUS_OK: Color32 = Color32::from_rgb(76, 220, 138);
pub const STATUS_WARN: Color32 = Color32::from_rgb(250, 194, 88);
pub const STATUS_ERR: Color32 = Color32::from_rgb(250, 118, 108);

/// Applies the specified Apple Liquid Glass `ThemeMode` to an `egui::Context`.
pub fn apply_theme(ctx: &egui::Context, theme_mode: ThemeMode) {
    ctx.data_mut(|d| d.insert_temp(mode_key(), theme_mode));
    let p = palette(theme_mode);
    let mut visuals = match theme_mode {
        ThemeMode::LuminousGlass => egui::Visuals::dark(),
        ThemeMode::GlacierLight => egui::Visuals::light(),
    };
    visuals.dark_mode = theme_mode == ThemeMode::LuminousGlass;
    visuals.override_text_color = None;
    visuals.panel_fill = p.panel_bg;
    visuals.window_fill = p.window_bg;
    visuals.extreme_bg_color = p.histogram_bg;
    visuals.faint_bg_color = p.glass_well_bg;
    visuals.code_bg_color = p.histogram_bg;

    visuals.window_corner_radius = CornerRadius::same(SURFACE_RADIUS);
    visuals.window_stroke = Stroke::new(1.0_f32, p.glass_border_strong);
    visuals.menu_corner_radius = CornerRadius::same(RADIUS);

    visuals.selection.bg_fill = p.accent_glass;
    visuals.selection.stroke = Stroke::new(1.0_f32, p.accent_border);

    visuals.widgets.noninteractive.bg_fill = p.panel_bg;
    visuals.widgets.noninteractive.weak_bg_fill = p.glass_well_bg;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.glass_border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(RADIUS);

    visuals.widgets.inactive.bg_fill = p.glass_card_bg;
    visuals.widgets.inactive.weak_bg_fill = p.glass_card_bg;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(RADIUS);

    visuals.widgets.hovered.bg_fill = p.glass_card_hover;
    visuals.widgets.hovered.weak_bg_fill = p.glass_card_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.glass_border_strong);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(RADIUS);
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = p.glass_active_pill;
    visuals.widgets.active.weak_bg_fill = p.accent_glass;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent_border);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.active.corner_radius = CornerRadius::same(RADIUS);
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = p.glass_active_pill;
    visuals.widgets.open.weak_bg_fill = p.glass_card_hover;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, p.accent_border);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    visuals.widgets.open.corner_radius = CornerRadius::same(RADIUS);

    let shadow_alpha = if theme_mode == ThemeMode::LuminousGlass { 118 } else { 52 };
    visuals.popup_shadow = egui::Shadow {
        offset: [0, 6],
        blur: 20,
        spread: 0,
        color: Color32::from_black_alpha(shadow_alpha),
    };
    visuals.window_shadow = egui::Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(shadow_alpha.saturating_add(24)),
    };

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (TextStyle::Heading, FontId::new(15.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(12.5, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(12.0, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(11.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(11.5, FontFamily::Monospace)),
    ]
    .into();
    style.spacing.item_spacing = Vec2::splat(GAP);
    style.spacing.button_padding = Vec2::new(8.0, 4.0);
    style.spacing.interact_size = Vec2::new(CONTROL_H, 22.0);
    style.spacing.indent = 12.0;
    style.spacing.scroll = egui::style::ScrollStyle {
        floating: false,
        bar_width: 6.0,
        handle_min_length: 28.0,
        bar_inner_margin: 3.0,
        bar_outer_margin: 2.0,
        ..egui::style::ScrollStyle::solid()
    };
    ctx.set_style(style);
}

/// Installs crisp Windows CJK UI fonts (preferring Microsoft YaHei for clean HiDPI rendering).
pub fn install_cjk_fonts(ctx: &egui::Context) -> String {
    const CANDIDATES: &[&str] = &[
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\Deng.ttf",
        "C:\\Windows\\Fonts\\simhei.ttf",
        "C:\\Windows\\Fonts\\simsun.ttc",
    ];
    for path in CANDIDATES {
        let Ok(bytes) = std::fs::read(path) else { continue };
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("cjk".to_owned(), egui::FontData::from_owned(bytes).into());
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "cjk".to_owned());
        fonts.families.entry(FontFamily::Monospace).or_default().push("cjk".to_owned());
        ctx.set_fonts(fonts);
        return format!(
            "字体：{}",
            Path::new(path).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
        );
    }
    "未找到中文字体，界面文字可能显示为方块".to_string()
}

/// Procedural vector icon catalog (100% original geometry, HiDPI sharp).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Color,
    Filter,
    Portrait,
    Background,
    Cloth,
    Repair,
    Crop,
    Packs,
    AiMagic,
    SavePreset,
    Hand,
    Liquify,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    Filmstrip,
    Presets,
    Compare,
    SplitAb,
    Undo,
    History,
    Redo,
    Reset,
    Link,
    Unlink,
    Face,
    FolderOpen,
    Save,
    Settings,
    TaskQueue,
    Pinch,
    Bloat,
    Restore,
    Minimize,
    Maximize,
    RestoreWindow,
    Close,
    Sun,
    Moon,
    OriginalPreset,
}

/// Draws a crisp procedural vector icon centered at `c` within box `s x s`.
pub fn draw_icon(p: &egui::Painter, c: Pos2, s: f32, icon: Icon, color: Color32) {
    let r = s * 0.5;
    let st = Stroke::new((s * 0.095).clamp(1.25, 1.8), color);
    let thin = Stroke::new((s * 0.075).clamp(1.0, 1.4), color);
    let pt = |dx: f32, dy: f32| Pos2::new(c.x + dx * r, c.y + dy * r);

    match icon {
        Icon::Color => {
            p.circle_stroke(pt(0.0, -0.32), r * 0.40, st);
            p.circle_stroke(pt(-0.32, 0.26), r * 0.40, st);
            p.circle_stroke(pt(0.32, 0.26), r * 0.40, st);
        }
        Icon::Filter => {
            let top = pt(0.0, -0.78);
            let lt = pt(-0.68, -0.38);
            let rt = pt(0.68, -0.38);
            let mid = pt(0.0, 0.02);
            let lb = pt(-0.68, 0.40);
            let rb = pt(0.68, 0.40);
            let bot = pt(0.0, 0.80);
            for (a, b) in [(top, lt), (top, rt), (lt, lb), (rt, rb), (lb, bot), (rb, bot)] {
                p.line_segment([a, b], st);
            }
            for (a, b) in [(lt, mid), (rt, mid), (mid, bot)] {
                p.line_segment([a, b], thin);
            }
        }
        Icon::Portrait => {
            p.circle_stroke(pt(0.0, -0.30), r * 0.36, st);
            let arc = [
                pt(-0.64, 0.72),
                pt(-0.48, 0.36),
                pt(-0.20, 0.24),
                pt(0.20, 0.24),
                pt(0.48, 0.36),
                pt(0.64, 0.72),
            ];
            p.add(egui::Shape::line(arc.to_vec(), st));
        }
        Icon::Background => {
            let frame = Rect::from_center_size(c, Vec2::splat(s * 0.82));
            p.rect_stroke(frame, CornerRadius::same(2), st, egui::StrokeKind::Middle);
            p.circle_filled(pt(-0.34, -0.30), r * 0.14, color);
            let mtn = [pt(-0.64, 0.56), pt(-0.18, 0.04), pt(0.14, 0.34), pt(0.36, 0.12), pt(0.66, 0.56)];
            p.add(egui::Shape::line(mtn.to_vec(), thin));
        }
        Icon::Repair => {
            let a = pt(-0.39, 0.39);
            let b = pt(0.39, -0.39);
            let d = Vec2::splat(0.23 * r);
            p.line_segment([a + d, b + d], st);
            p.line_segment([a - d, b - d], st);
            for (center, angle) in [(a, std::f32::consts::FRAC_PI_4), (b, -3.0 * std::f32::consts::FRAC_PI_4)] {
                let arc = (0..=10).map(|i| {
                    center + Vec2::angled(angle + i as f32 * std::f32::consts::PI / 10.0) * d.length()
                }).collect();
                p.add(egui::Shape::line(arc, st));
            }
            p.line_segment([pt(-0.18, 0.18) - d, pt(-0.18, 0.18) + d], thin);
            p.line_segment([pt(0.18, -0.18) - d, pt(0.18, -0.18) + d], thin);
        }
        Icon::Cloth => {
            let pts = [
                pt(-0.30, -0.68),
                pt(-0.74, -0.34),
                pt(-0.56, -0.04),
                pt(-0.42, -0.14),
                pt(-0.42, 0.72),
                pt(0.42, 0.72),
                pt(0.42, -0.14),
                pt(0.56, -0.04),
                pt(0.74, -0.34),
                pt(0.30, -0.68),
                pt(0.14, -0.46),
                pt(-0.14, -0.46),
                pt(-0.30, -0.68),
            ];
            p.add(egui::Shape::line(pts.to_vec(), st));
        }
        Icon::Crop => {
            p.add(egui::Shape::line(vec![pt(-0.44, -0.78), pt(-0.44, 0.44), pt(0.78, 0.44)], st));
            p.add(egui::Shape::line(vec![pt(-0.78, -0.44), pt(0.44, -0.44), pt(0.44, 0.78)], st));
        }
        Icon::Packs => {
            let sz = r * 0.62;
            for (dx, dy) in [(-0.42, -0.42), (0.42, -0.42), (-0.42, 0.42), (0.42, 0.42)] {
                let rc = Rect::from_center_size(pt(dx, dy), Vec2::splat(sz));
                p.rect_stroke(rc, CornerRadius::same(2), st, egui::StrokeKind::Middle);
            }
        }
        Icon::AiMagic => {
            let star = [
                pt(0.0, -0.82),
                pt(0.20, -0.20),
                pt(0.82, 0.0),
                pt(0.20, 0.20),
                pt(0.0, 0.82),
                pt(-0.20, 0.20),
                pt(-0.82, 0.0),
                pt(-0.20, -0.20),
                pt(0.0, -0.82),
            ];
            p.add(egui::Shape::line(star.to_vec(), st));
            p.circle_filled(pt(0.56, -0.56), r * 0.12, color);
        }
        Icon::SavePreset => {
            let poly = [pt(-0.48, -0.74), pt(0.48, -0.74), pt(0.48, 0.76), pt(0.0, 0.42), pt(-0.48, 0.76), pt(-0.48, -0.74)];
            p.add(egui::Shape::line(poly.to_vec(), st));
            p.line_segment([pt(-0.22, -0.14), pt(0.22, -0.14)], thin);
            p.line_segment([pt(0.0, -0.36), pt(0.0, 0.08)], thin);
        }
        Icon::Hand => {
            p.line_segment([pt(-0.72, 0.0), pt(0.72, 0.0)], st);
            p.line_segment([pt(0.0, -0.72), pt(0.0, 0.72)], st);
            p.add(egui::Shape::line(vec![pt(-0.46, -0.24), pt(-0.72, 0.0), pt(-0.46, 0.24)], thin));
            p.add(egui::Shape::line(vec![pt(0.46, -0.24), pt(0.72, 0.0), pt(0.46, 0.24)], thin));
            p.add(egui::Shape::line(vec![pt(-0.24, -0.46), pt(0.0, -0.72), pt(0.24, -0.46)], thin));
            p.add(egui::Shape::line(vec![pt(-0.24, 0.46), pt(0.0, 0.72), pt(0.24, 0.46)], thin));
        }
        Icon::Liquify => {
            let w1 = [pt(-0.70, -0.28), pt(-0.25, -0.55), pt(0.25, -0.02), pt(0.70, -0.28)];
            let w2 = [pt(-0.70, 0.28), pt(-0.25, 0.02), pt(0.25, 0.55), pt(0.70, 0.28)];
            p.add(egui::Shape::line(w1.to_vec(), st));
            p.add(egui::Shape::line(w2.to_vec(), st));
        }
        Icon::ZoomIn | Icon::ZoomOut => {
            let lens = pt(-0.14, -0.14);
            p.circle_stroke(lens, r * 0.56, st);
            p.line_segment([pt(0.28, 0.28), pt(0.74, 0.74)], st);
            p.line_segment([Pos2::new(lens.x - r * 0.30, lens.y), Pos2::new(lens.x + r * 0.30, lens.y)], st);
            if matches!(icon, Icon::ZoomIn) {
                p.line_segment([Pos2::new(lens.x, lens.y - r * 0.30), Pos2::new(lens.x, lens.y + r * 0.30)], st);
            }
        }
        Icon::ZoomFit => {
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                p.add(egui::Shape::line(
                    vec![
                        pt(sx * 0.28, sy * 0.68),
                        pt(sx * 0.68, sy * 0.68),
                        pt(sx * 0.68, sy * 0.28),
                    ],
                    st,
                ));
            }
        }
        Icon::Filmstrip => {
            let box_r = Rect::from_center_size(c, Vec2::new(s * 0.84, s * 0.64));
            p.rect_stroke(box_r, CornerRadius::same(2), st, egui::StrokeKind::Middle);
            p.line_segment([pt(-0.26, -0.60), pt(-0.26, 0.60)], thin);
            p.line_segment([pt(0.26, -0.60), pt(0.26, 0.60)], thin);
        }
        Icon::Presets => {
            for (dy, kx) in [(-0.46_f32, -0.22_f32), (0.0, 0.28), (0.46, -0.10)] {
                p.line_segment([pt(-0.72, dy), pt(0.72, dy)], thin);
                p.circle_filled(pt(kx, dy), r * 0.19, color);
            }
        }
        Icon::Compare => {
            let rc = Rect::from_center_size(c, Vec2::splat(s * 0.78));
            p.rect_stroke(rc, CornerRadius::same(2), st, egui::StrokeKind::Middle);
            let left = Rect::from_min_max(rc.left_top(), Pos2::new(c.x, rc.bottom()));
            p.rect_filled(left, CornerRadius::same(1), color.gamma_multiply(0.35));
            p.line_segment([pt(0.0, -0.82), pt(0.0, 0.82)], st);
        }
        Icon::SplitAb => {
            let rc = Rect::from_center_size(c, Vec2::new(s * 0.84, s * 0.68));
            p.rect_stroke(rc, CornerRadius::same(2), thin, egui::StrokeKind::Middle);
            p.line_segment([pt(0.0, -0.84), pt(0.0, 0.84)], st);
            p.add(egui::Shape::line(vec![pt(-0.28, -0.18), pt(-0.52, 0.0), pt(-0.28, 0.18)], thin));
            p.add(egui::Shape::line(vec![pt(0.28, -0.18), pt(0.52, 0.0), pt(0.28, 0.18)], thin));
        }
        Icon::History => {
            p.circle_stroke(c, r * 0.77, st);
            p.add(egui::Shape::line(vec![pt(0.0, -0.49), c, pt(0.36, 0.21)], st));
        }
        Icon::Undo => {
            let arc = [pt(-0.62, -0.16), pt(0.14, -0.16), pt(0.56, 0.06), pt(0.56, 0.44), pt(0.18, 0.62)];
            p.add(egui::Shape::line(arc.to_vec(), st));
            p.add(egui::Shape::line(vec![pt(-0.28, -0.52), pt(-0.64, -0.16), pt(-0.28, 0.20)], st));
        }
        Icon::Redo => {
            let arc = [pt(0.62, -0.16), pt(-0.14, -0.16), pt(-0.56, 0.06), pt(-0.56, 0.44), pt(-0.18, 0.62)];
            p.add(egui::Shape::line(arc.to_vec(), st));
            p.add(egui::Shape::line(vec![pt(0.28, -0.52), pt(0.64, -0.16), pt(0.28, 0.20)], st));
        }
        Icon::Reset => {
            let mut pts = Vec::with_capacity(14);
            for i in 0..=12 {
                let a = -0.35 + (i as f32 / 12.0) * 4.9;
                pts.push(Pos2::new(c.x + a.cos() * r * 0.62, c.y + a.sin() * r * 0.62));
            }
            p.add(egui::Shape::line(pts, st));
            p.add(egui::Shape::line(vec![pt(0.22, -0.68), pt(0.58, -0.24), pt(0.14, -0.18)], thin));
        }
        Icon::Link => {
            let l = Rect::from_min_max(pt(-0.76, -0.28), pt(-0.08, 0.28));
            let rr = Rect::from_min_max(pt(0.08, -0.28), pt(0.76, 0.28));
            p.rect_stroke(l, CornerRadius::same(4), st, egui::StrokeKind::Middle);
            p.rect_stroke(rr, CornerRadius::same(4), st, egui::StrokeKind::Middle);
            p.line_segment([pt(-0.24, 0.0), pt(0.24, 0.0)], st);
        }
        Icon::Unlink => {
            let l = Rect::from_min_max(pt(-0.80, -0.28), pt(-0.18, 0.28));
            let rr = Rect::from_min_max(pt(0.18, -0.28), pt(0.80, 0.28));
            p.rect_stroke(l, CornerRadius::same(4), thin, egui::StrokeKind::Middle);
            p.rect_stroke(rr, CornerRadius::same(4), thin, egui::StrokeKind::Middle);
            p.line_segment([pt(-0.14, -0.56), pt(0.14, 0.56)], thin);
        }
        Icon::Face => {
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                p.add(egui::Shape::line(
                    vec![
                        pt(sx * 0.34, sy * 0.74),
                        pt(sx * 0.74, sy * 0.74),
                        pt(sx * 0.74, sy * 0.34),
                    ],
                    thin,
                ));
            }
            p.circle_stroke(pt(0.0, -0.06), r * 0.36, st);
        }
        Icon::FolderOpen => {
            let poly = [
                pt(-0.74, -0.54),
                pt(-0.18, -0.54),
                pt(0.0, -0.32),
                pt(0.74, -0.32),
                pt(0.74, 0.62),
                pt(-0.74, 0.62),
                pt(-0.74, -0.54),
            ];
            p.add(egui::Shape::line(poly.to_vec(), st));
        }
        Icon::Save => {
            let poly = [
                pt(-0.68, -0.68),
                pt(0.42, -0.68),
                pt(0.68, -0.42),
                pt(0.68, 0.68),
                pt(-0.68, 0.68),
                pt(-0.68, -0.68),
            ];
            p.add(egui::Shape::line(poly.to_vec(), st));
            p.rect_stroke(Rect::from_min_max(pt(-0.38, -0.68), pt(0.28, -0.20)), CornerRadius::ZERO, thin, egui::StrokeKind::Middle);
            p.rect_stroke(Rect::from_min_max(pt(-0.42, 0.14), pt(0.42, 0.68)), CornerRadius::ZERO, thin, egui::StrokeKind::Middle);
        }
        Icon::Settings => {
            for (x, y) in [(-0.3, -0.62), (0.32, 0.0), (-0.18, 0.62)] {
                p.line_segment([pt(-0.82, y), pt(x - 0.2, y)], thin);
                p.line_segment([pt(x + 0.2, y), pt(0.82, y)], thin);
                p.circle_stroke(pt(x, y), r * 0.19, thin);
            }
        }
        Icon::TaskQueue => {
            let tray = [pt(-0.72, 0.22), pt(-0.72, 0.68), pt(0.72, 0.68), pt(0.72, 0.22)];
            p.add(egui::Shape::line(tray.to_vec(), st));
            p.line_segment([pt(0.0, -0.72), pt(0.0, 0.28)], st);
            p.add(egui::Shape::line(vec![pt(-0.34, -0.06), pt(0.0, 0.30), pt(0.34, -0.06)], st));
        }
        Icon::Pinch => {
            p.circle_filled(c, r * 0.14, color);
            for (sx, sy) in [(-1.0_f32, -1.0_f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                p.line_segment([pt(sx * 0.76, sy * 0.76), pt(sx * 0.30, sy * 0.30)], thin);
            }
            p.circle_stroke(c, r * 0.58, thin);
        }
        Icon::Bloat => {
            p.circle_stroke(c, r * 0.42, st);
            for (dx, dy) in [(0.0_f32, -1.0_f32), (0.0, 1.0), (-1.0, 0.0), (1.0, 0.0)] {
                p.line_segment([pt(dx * 0.52, dy * 0.52), pt(dx * 0.84, dy * 0.84)], thin);
            }
        }
        Icon::Restore => {
            p.circle_stroke(c, r * 0.64, thin);
            p.line_segment([pt(-0.28, -0.28), pt(0.28, 0.28)], st);
            p.line_segment([pt(0.28, -0.28), pt(-0.28, 0.28)], st);
        }
        Icon::Minimize => {
            p.line_segment([pt(-0.56, 0.08), pt(0.56, 0.08)], st);
        }
        Icon::Maximize => {
            let rc = Rect::from_center_size(c, Vec2::splat(s * 0.62));
            p.rect_stroke(rc, CornerRadius::same(1), thin, egui::StrokeKind::Middle);
        }
        Icon::RestoreWindow => {
            let back = Rect::from_min_max(pt(-0.22, -0.58), pt(0.58, 0.22));
            let front = Rect::from_min_max(pt(-0.56, -0.22), pt(0.24, 0.58));
            p.rect_stroke(back, CornerRadius::same(1), thin, egui::StrokeKind::Middle);
            p.rect_stroke(front, CornerRadius::same(1), thin, egui::StrokeKind::Middle);
        }
        Icon::Close => {
            p.line_segment([pt(-0.50, -0.50), pt(0.50, 0.50)], st);
            p.line_segment([pt(0.50, -0.50), pt(-0.50, 0.50)], st);
        }
        Icon::Sun => {
            p.circle_stroke(c, r * 0.36, st);
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::TAU / 8.0;
                p.line_segment(
                    [
                        Pos2::new(c.x + a.cos() * r * 0.54, c.y + a.sin() * r * 0.54),
                        Pos2::new(c.x + a.cos() * r * 0.80, c.y + a.sin() * r * 0.80),
                    ],
                    thin,
                );
            }
        }
        Icon::Moon => {
            // Crisp crescent moon arc
            let mut outer = Vec::with_capacity(14);
            for i in 0..=12 {
                let a = 0.65 + (i as f32 / 12.0) * 4.45;
                outer.push(Pos2::new(c.x + a.cos() * r * 0.62, c.y + a.sin() * r * 0.62));
            }
            p.add(egui::Shape::line(outer, st));
            let mut inner = Vec::with_capacity(10);
            for i in 0..=8 {
                let a = 1.05 + (i as f32 / 8.0) * 3.65;
                inner.push(Pos2::new(c.x + r * 0.26 + a.cos() * r * 0.46, c.y - r * 0.14 + a.sin() * r * 0.46));
            }
            p.add(egui::Shape::line(inner, thin));
        }
        Icon::OriginalPreset => {
            // Clean legacy-style prohibition/original reset emblem (circle + crisp diagonal slash)
            p.circle_stroke(c, r * 0.64, st);
            p.line_segment([pt(-0.44, 0.44), pt(0.44, -0.44)], st);
        }
    }
}
