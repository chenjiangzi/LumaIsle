//! Neutral studio surfaces and a photo-aware backdrop for floating tools.

use eframe::egui::{
    self, Color32, CornerRadius, Mesh, Pos2, Rect, Stroke, TextureHandle, epaint::Vertex,
};

use crate::theme::{self, ThemeMode};

/// Soft 4-quadrant ambient colors sampled from the active photograph (like Apple Photos Tahoe).
#[derive(Clone, Copy, Debug)]
pub struct PhotoAmbient {
    pub tl: Color32,
    pub tr: Color32,
    pub bl: Color32,
    pub br: Color32,
}

impl Default for PhotoAmbient {
    fn default() -> Self {
        Self {
            tl: Color32::from_rgb(76, 136, 218),
            tr: Color32::from_rgb(112, 146, 224),
            bl: Color32::from_rgb(82, 118, 178),
            br: Color32::from_rgb(126, 112, 206),
        }
    }
}

/// Visual elevation class for a Liquid Glass surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassKind {
    /// Floating translucent capsule over live canvas (bottom HUD, top context pill).
    FloatingCapsule,
    /// Recessed inner glass well (darkboxes, histogram frame, model selector card).
    Well,
    /// Interactive card / tile (preset card, filmstrip card, cosmetic tile).
    Card,
    /// Sliding active pill inside segmented controls or vertical rail.
    ActivePill,
}

/// Computes a smooth blurred ~128px glass backdrop image AND 4-quadrant ambient colors from a rendered frame.
/// Runs once per preview upload (<0.4ms) so UI frames pay zero blur cost.
pub fn build_glass_backdrop(src: &egui::ColorImage) -> (egui::ColorImage, PhotoAmbient) {
    let [sw, sh] = src.size;
    if sw == 0 || sh == 0 || src.pixels.is_empty() {
        return (egui::ColorImage::new([2, 2], Color32::from_rgb(42, 48, 60)), PhotoAmbient::default());
    }
    let long = sw.max(sh);
    let target_long = 128usize;
    let scale = (target_long as f32 / long as f32).min(1.0);
    let dw = ((sw as f32 * scale).round() as usize).clamp(4, target_long);
    let dh = ((sh as f32 * scale).round() as usize).clamp(4, target_long);

    let mut buf = vec![[0.0f32; 3]; dw * dh];
    for y in 0..dh {
        let sy = ((y as f32 + 0.5) * sh as f32 / dh as f32).min((sh - 1) as f32) as usize;
        for x in 0..dw {
            let sx = ((x as f32 + 0.5) * sw as f32 / dw as f32).min((sw - 1) as f32) as usize;
            let px = src.pixels[sy * sw + sx];
            buf[y * dw + x] = [px.r() as f32, px.g() as f32, px.b() as f32];
        }
    }

    // Two-pass separable box blur (radius = 6) -> silky Gaussian-like frosted glass blur
    let mut tmp = vec![[0.0f32; 3]; dw * dh];
    for _ in 0..2 {
        box_blur_h(&buf, &mut tmp, dw, dh, 6);
        box_blur_v(&tmp, &mut buf, dw, dh, 6);
    }

    // Extract 4-quadrant ambient tones
    let sample_quad = |x0: usize, x1: usize, y0: usize, y1: usize| -> Color32 {
        let mut acc = [0.0f32; 3];
        let mut cnt = 0.0f32;
        for y in y0..y1 {
            for x in x0..x1 {
                let c = buf[y * dw + x];
                acc[0] += c[0];
                acc[1] += c[1];
                acc[2] += c[2];
                cnt += 1.0;
            }
        }
        let inv = 1.0 / cnt.max(1.0);
        Color32::from_rgb(
            (acc[0] * inv).clamp(0.0, 255.0) as u8,
            (acc[1] * inv).clamp(0.0, 255.0) as u8,
            (acc[2] * inv).clamp(0.0, 255.0) as u8,
        )
    };
    let mx = dw / 2;
    let my = dh / 2;
    let ambient = PhotoAmbient {
        tl: sample_quad(0, mx.max(1), 0, my.max(1)),
        tr: sample_quad(mx, dw, 0, my.max(1)),
        bl: sample_quad(0, mx.max(1), my, dh),
        br: sample_quad(mx, dw, my, dh),
    };

    let pixels = buf
        .into_iter()
        .map(|c| {
            Color32::from_rgb(
                c[0].clamp(0.0, 255.0) as u8,
                c[1].clamp(0.0, 255.0) as u8,
                c[2].clamp(0.0, 255.0) as u8,
            )
        })
        .collect();
    (egui::ColorImage { size: [dw, dh], pixels }, ambient)
}

fn box_blur_h(src: &[[f32; 3]], dst: &mut [[f32; 3]], w: usize, h: usize, r: usize) {
    let win = (2 * r + 1) as f32;
    for y in 0..h {
        let row = y * w;
        let mut sum = [0.0f32; 3];
        for dx in -(r as isize)..=(r as isize) {
            let x = dx.clamp(0, (w - 1) as isize) as usize;
            let c = src[row + x];
            sum[0] += c[0];
            sum[1] += c[1];
            sum[2] += c[2];
        }
        for x in 0..w {
            dst[row + x] = [sum[0] / win, sum[1] / win, sum[2] / win];
            let sub_x = (x as isize - r as isize).clamp(0, (w - 1) as isize) as usize;
            let add_x = (x as isize + r as isize + 1).clamp(0, (w - 1) as isize) as usize;
            let cs = src[row + sub_x];
            let ca = src[row + add_x];
            sum[0] += ca[0] - cs[0];
            sum[1] += ca[1] - cs[1];
            sum[2] += ca[2] - cs[2];
        }
    }
}

fn box_blur_v(src: &[[f32; 3]], dst: &mut [[f32; 3]], w: usize, h: usize, r: usize) {
    let win = (2 * r + 1) as f32;
    for x in 0..w {
        let mut sum = [0.0f32; 3];
        for dy in -(r as isize)..=(r as isize) {
            let y = dy.clamp(0, (h - 1) as isize) as usize;
            let c = src[y * w + x];
            sum[0] += c[0];
            sum[1] += c[1];
            sum[2] += c[2];
        }
        for y in 0..h {
            dst[y * w + x] = [sum[0] / win, sum[1] / win, sum[2] / win];
            let sub_y = (y as isize - r as isize).clamp(0, (h - 1) as isize) as usize;
            let add_y = (y as isize + r as isize + 1).clamp(0, (h - 1) as isize) as usize;
            let cs = src[sub_y * w + x];
            let ca = src[add_y * w + x];
            sum[0] += ca[0] - cs[0];
            sum[1] += ca[1] - cs[1];
            sum[2] += ca[2] - cs[2];
        }
    }
}

/// Helper: paints a smooth 4-corner bilinear vertex-colored gradient quad (zero banding).
pub fn paint_quad_gradient(
    painter: &egui::Painter,
    rect: Rect,
    tl: Color32,
    tr: Color32,
    bl: Color32,
    br: Color32,
) {
    let mut mesh = Mesh::default();
    let uv = Pos2::ZERO;
    mesh.vertices = vec![
        Vertex { pos: rect.left_top(), uv, color: tl },
        Vertex { pos: rect.right_top(), uv, color: tr },
        Vertex { pos: rect.right_bottom(), uv, color: br },
        Vertex { pos: rect.left_bottom(), uv, color: bl },
    ];
    mesh.indices = vec![0, 1, 2, 0, 2, 3];
    painter.add(egui::Shape::mesh(mesh));
}

/// Helper: paints a mathematically smooth radial gradient glow (center_col -> transparent at radius).
/// Zero hard edges — unlike `painter.circle_filled`, the perimeter dissolves smoothly to alpha 0.
pub fn paint_radial_glow(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    center_col: Color32,
) {
    if radius <= 1.0 || center_col.a() == 0 {
        return;
    }
    let segments = 36usize;
    let mut mesh = Mesh::default();
    let uv = Pos2::ZERO;
    mesh.vertices.push(Vertex { pos: center, uv, color: center_col });
    let edge = Color32::from_rgba_unmultiplied(center_col.r(), center_col.g(), center_col.b(), 0);
    for i in 0..=segments {
        let a = (i as f32 / segments as f32) * std::f32::consts::TAU;
        mesh.vertices.push(Vertex {
            pos: Pos2::new(center.x + a.cos() * radius, center.y + a.sin() * radius),
            uv,
            color: edge,
        });
    }
    for i in 1..=segments as u32 {
        mesh.indices.extend_from_slice(&[0, i, i + 1]);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// A small amount of ambient color keeps the background continuous at the image edge.
pub fn paint_studio_backdrop(
    painter: &egui::Painter,
    rect: Rect,
    mode: ThemeMode,
    ambient: PhotoAmbient,
) {
    let pal = theme::palette(mode);
    let mix = |base: Color32, tint: Color32, alpha: f32| -> Color32 {
        let a = alpha.clamp(0.0, 1.0);
        Color32::from_rgb(
            (base.r() as f32 * (1.0 - a) + tint.r() as f32 * a).round() as u8,
            (base.g() as f32 * (1.0 - a) + tint.g() as f32 * a).round() as u8,
            (base.b() as f32 * (1.0 - a) + tint.b() as f32 * a).round() as u8,
        )
    };
    let strength = match mode {
        ThemeMode::LuminousGlass => 0.014,
        ThemeMode::GlacierLight => 0.025,
    };
    paint_quad_gradient(
        painter,
        rect,
        mix(pal.canvas_top, ambient.tl, strength),
        mix(pal.canvas_top, ambient.tr, strength),
        mix(pal.canvas_bottom, ambient.bl, strength * 0.85),
        mix(pal.canvas_bottom, ambient.br, strength * 0.85),
    );
}

/// Paints a real GPU-blurred slice of the active photograph behind a floating glass capsule/window
/// with subtle 1.04x convex lens magnification (Snell's law edge refraction look).
pub fn paint_refracted_photo_backdrop(
    painter: &egui::Painter,
    glass_rect: Rect,
    photo_target: Option<Rect>,
    backdrop_tex: Option<&TextureHandle>,
    alpha: u8,
) {
    let (Some(target), Some(tex)) = (photo_target, backdrop_tex) else { return };
    let overlap = glass_rect.intersect(target);
    if overlap.width() <= 2.0 || overlap.height() <= 2.0 {
        return;
    }
    let tw = target.width().max(1.0);
    let th = target.height().max(1.0);
    let mut u0 = ((overlap.left() - target.left()) / tw).clamp(0.0, 1.0);
    let mut v0 = ((overlap.top() - target.top()) / th).clamp(0.0, 1.0);
    let mut u1 = ((overlap.right() - target.left()) / tw).clamp(0.0, 1.0);
    let mut v1 = ((overlap.bottom() - target.top()) / th).clamp(0.0, 1.0);

    // Subtle 1.04x convex glass magnification around the capsule center
    let uc = (u0 + u1) * 0.5;
    let vc = (v0 + v1) * 0.5;
    let lens = 1.0 / 1.04;
    u0 = (uc + (u0 - uc) * lens).clamp(0.0, 1.0);
    u1 = (uc + (u1 - uc) * lens).clamp(0.0, 1.0);
    v0 = (vc + (v0 - vc) * lens).clamp(0.0, 1.0);
    v1 = (vc + (v1 - vc) * lens).clamp(0.0, 1.0);

    painter.with_clip_rect(glass_rect.shrink(1.5)).image(
        tex.id(),
        overlap,
        Rect::from_min_max(Pos2::new(u0, v0), Pos2::new(u1, v1)),
        Color32::from_rgba_unmultiplied(255, 255, 255, alpha),
    );
}

/// Keep controls matte. A subtle highlight separates floating tools from the photo.
#[allow(clippy::too_many_arguments)]
pub fn paint_glass_surface(
    painter: &egui::Painter,
    rect: Rect,
    radius: u8,
    kind: GlassKind,
    mode: ThemeMode,
    hover_t: f32,
    active_t: f32,
    pointer_pos: Option<Pos2>,
) {
    let pal = theme::palette(mode);
    let cr = CornerRadius::same(radius);
    let h = hover_t.clamp(0.0, 1.0);
    let a = active_t.clamp(0.0, 1.0);

    // 1. Base frosted glass body fill
    let base_fill = match kind {
        GlassKind::FloatingCapsule => pal.glass_capsule_bg,
        GlassKind::Well => pal.glass_well_bg,
        GlassKind::Card => {
            if a > 0.05 {
                lerp_color(pal.glass_card_bg, pal.accent_glass, a)
            } else if h > 0.01 {
                lerp_color(pal.glass_card_bg, pal.glass_card_hover, h)
            } else {
                pal.glass_card_bg
            }
        }
        GlassKind::ActivePill => pal.glass_active_pill,
    };
    painter.rect_filled(rect, cr, base_fill);

    let inner = rect.shrink(1.0);
    if matches!(kind, GlassKind::FloatingCapsule) && inner.width() > 4.0 && inner.height() > 8.0 {
        if let Some(pos) = pointer_pos.filter(|_| h > 0.02) {
            let clipped = painter.with_clip_rect(inner);
            paint_radial_glow(&clipped, pos, 64.0, Color32::from_white_alpha((h * 6.0) as u8));
        }
    }

    let stroke_col = if a > 0.05 {
        lerp_color(pal.glass_border, pal.accent_border, a)
    } else if h > 0.01 {
        lerp_color(pal.glass_border, pal.glass_border_strong, h)
    } else {
        pal.glass_border
    };
    painter.rect_stroke(rect, cr, Stroke::new(1.0_f32, stroke_col), egui::StrokeKind::Inside);
}

#[inline]
pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgba_premultiplied(
        (a.r() as f32 + (b.r() as f32 - a.r() as f32) * t).round() as u8,
        (a.g() as f32 + (b.g() as f32 - a.g() as f32) * t).round() as u8,
        (a.b() as f32 + (b.b() as f32 - a.b() as f32) * t).round() as u8,
        (a.a() as f32 + (b.a() as f32 - a.a() as f32) * t).round() as u8,
    )
}

pub fn paint_shadow(painter: &egui::Painter, target: Rect, mode: ThemeMode, radius: u8) {
    let shadow = egui::Shadow {
        offset: [0, 3],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(if mode == ThemeMode::LuminousGlass { 88 } else { 38 }),
    };
    painter.add(shadow.as_shape(target, CornerRadius::same(radius)));
}
