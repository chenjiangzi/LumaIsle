//! 颜色分级色轮（阴影 / 中间调 / 高光 / 全局）+ 明度 + 混合/平衡。
//! 支持双击色轮复位，以及拖动起止信号用于单步撤销。

use eframe::egui::{self, Color32, Sense, Shape, Stroke, Vec2, epaint::WHITE_UV};
use lumacore::{color::hsv_to_rgb, params::Params};

use crate::{theme, widgets::{self, TrackStyle}};

#[derive(Clone, Copy, Debug, Default)]
pub struct GradeOutcome {
    pub changed: bool,
    pub drag_started: bool,
    pub drag_stopped: bool,
    pub discrete: bool,
}

fn colour(h: f32, s: f32) -> Color32 {
    let [r, g, b] = hsv_to_rgb([h.rem_euclid(360.0), s.clamp(0.0, 1.0), 1.0]);
    Color32::from_rgb((r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8)
}

fn wheel(ui: &mut egui::Ui, size: f32, h: &mut f32, s: &mut f32) -> GradeOutcome {
    let pal = theme::current(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
    let centre = rect.center();
    let radius = size * 0.5 - 4.0;
    let painter = ui.painter_at(rect);

    let mut mesh = egui::Mesh::default();
    let segments = 96;
    for i in 0..segments {
        let a0 = i as f32 / segments as f32 * std::f32::consts::TAU;
        let a1 = (i + 1) as f32 / segments as f32 * std::f32::consts::TAU;
        let c0 = colour(i as f32 / segments as f32 * 360.0, 1.0);
        let c1 = colour((i + 1) as f32 / segments as f32 * 360.0, 1.0);
        let base = mesh.vertices.len() as u32;
        mesh.vertices.push(egui::epaint::Vertex { pos: centre, uv: WHITE_UV, color: Color32::from_gray(172) });
        mesh.vertices.push(egui::epaint::Vertex { pos: centre + Vec2::new(a0.cos(), a0.sin()) * radius, uv: WHITE_UV, color: c0 });
        mesh.vertices.push(egui::epaint::Vertex { pos: centre + Vec2::new(a1.cos(), a1.sin()) * radius, uv: WHITE_UV, color: c1 });
        mesh.indices.extend([base, base + 1, base + 2]);
    }
    painter.add(Shape::mesh(mesh));
    painter.circle_stroke(centre, radius, Stroke::new(1.2_f32, pal.glass_border_strong));
    // Subtle center crosshair
    painter.line_segment([centre - Vec2::new(4.0, 0.0), centre + Vec2::new(4.0, 0.0)], Stroke::new(0.8_f32, Color32::from_black_alpha(110)));
    painter.line_segment([centre - Vec2::new(0.0, 4.0), centre + Vec2::new(0.0, 4.0)], Stroke::new(0.8_f32, Color32::from_black_alpha(110)));

    let position = centre + Vec2::new(h.to_radians().cos(), h.to_radians().sin()) * (*s / 100.0 * radius);
    if *s > 0.5 {
        painter.line_segment([centre, position], Stroke::new(1.0_f32, Color32::from_white_alpha(160)));
    }
    painter.circle_filled(position, 4.5, colour(*h, (*s / 100.0).clamp(0.0, 1.0)));
    painter.circle_stroke(position, 5.5, Stroke::new(1.8_f32, Color32::WHITE));
    painter.circle_stroke(position, 6.8, Stroke::new(1.0_f32, Color32::from_rgb(20, 20, 24)));

    let mut out = GradeOutcome::default();
    if response.drag_started() {
        out.drag_started = true;
    }
    if response.drag_stopped() {
        out.drag_stopped = true;
    }
    if response.double_clicked() {
        if *h != 0.0 || *s != 0.0 {
            *h = 0.0;
            *s = 0.0;
            out.changed = true;
            out.discrete = true;
        }
    } else if response.clicked() || response.dragged() {
        if let Some(p) = response.interact_pointer_pos() {
            let d = p - centre;
            let angle = d.y.atan2(d.x).to_degrees().rem_euclid(360.0);
            let reach = (d.length() / radius * 100.0).clamp(0.0, 100.0);
            if (*h - angle).abs() > 0.01 || (*s - reach).abs() > 0.01 {
                *h = angle;
                *s = reach;
                out.changed = true;
                if !response.dragged() && !out.drag_started && !out.drag_stopped {
                    out.discrete = true;
                }
            }
        }
    }
    response.on_hover_text("拖动调整色相与饱和度；双击色轮复位");
    out
}

/// The four wheels of 颜色分级 plus 明度、混合、平衡.
pub fn show(ui: &mut egui::Ui, params: &mut Params) -> GradeOutcome {
    let mut out = GradeOutcome::default();
    let merge = |dst: &mut GradeOutcome, src: GradeOutcome| {
        dst.changed |= src.changed;
        dst.drag_started |= src.drag_started;
        dst.drag_stopped |= src.drag_stopped;
        dst.discrete |= src.discrete;
    };
    let merge_slider = |dst: &mut GradeOutcome, s: widgets::SliderOutcome| {
        dst.changed |= s.changed;
        dst.drag_started |= s.drag_started;
        dst.drag_stopped |= s.drag_stopped;
        dst.discrete |= s.discrete_change;
    };

    let col_w = ((ui.available_width() - 10.0) * 0.5).clamp(100.0, 138.0);
    let side = (col_w - 8.0).clamp(84.0, 114.0);

    for row in 0..2 {
        ui.horizontal(|ui| {
            for col in 0..2 {
                let (id, title, hue, sat, light) = match row * 2 + col {
                    0 => ("cg_sh", "阴影", &mut params.cg_shadows_h, &mut params.cg_shadows_s, &mut params.cg_shadows_l),
                    1 => ("cg_md", "中间调", &mut params.cg_midtones_h, &mut params.cg_midtones_s, &mut params.cg_midtones_l),
                    2 => ("cg_hi", "高光", &mut params.cg_highlights_h, &mut params.cg_highlights_s, &mut params.cg_highlights_l),
                    _ => ("cg_gl", "全局", &mut params.cg_global_h, &mut params.cg_global_s, &mut params.cg_global_l),
                };
                ui.allocate_ui(Vec2::new(col_w, side + 62.0), |ui| {
                    let pal = theme::current(ui.ctx());
                    ui.vertical_centered(|ui| {
                        ui.label(egui::RichText::new(title).size(11.5).strong().color(pal.text_secondary));
                        merge(&mut out, wheel(ui, side, hue, sat));
                    });
                    let s_out = widgets::precision_slider(ui, id, "明度", None, None, light, 0.0, 100.0, 50.0, TrackStyle::Standard);
                    merge_slider(&mut out, s_out);
                });
            }
        });
        ui.add_space(4.0);
    }

    ui.separator();
    merge_slider(
        &mut out,
        widgets::precision_slider(ui, "cg_blend", "混合", None, None, &mut params.cg_blend, 0.0, 100.0, 50.0, TrackStyle::Standard),
    );
    merge_slider(
        &mut out,
        widgets::precision_slider(ui, "cg_balance", "平衡", None, None, &mut params.cg_balance, -100.0, 100.0, 0.0, TrackStyle::Standard),
    );
    out
}
