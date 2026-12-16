//! Live RGB + Luminance histogram panel for 色彩调整 (matching legacy `#combined-histogram`).
//!
//! Bins are computed once whenever a new preview texture arrives so rendering each UI frame is O(256).

use eframe::egui::{self, Color32, CornerRadius, Pos2, Stroke, Vec2};

use crate::theme;

#[derive(Clone, Debug)]
pub struct Histogram {
    pub luma: [u32; 256],
    pub r: [u32; 256],
    pub g: [u32; 256],
    pub b: [u32; 256],
    /// Peak excluding the two outermost bins on each side, unless all tones are clipped.
    pub scale_max: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct HistogramChannels {
    pub luma: bool,
    pub red: bool,
    pub green: bool,
    pub blue: bool,
}

impl Default for HistogramChannels {
    fn default() -> Self {
        Self { luma: true, red: true, green: true, blue: true }
    }
}

impl Histogram {
    pub fn from_color_image(img: &egui::ColorImage) -> Self {
        let mut luma = [0u32; 256];
        let mut r = [0u32; 256];
        let mut g = [0u32; 256];
        let mut b = [0u32; 256];
        let n = img.pixels.len();
        // Stride for very large preview buffers so computation stays well under 0.5ms.
        let step = (n / 120_000).max(1);
        for px in img.pixels.iter().step_by(step) {
            let rv = px.r() as usize;
            let gv = px.g() as usize;
            let bv = px.b() as usize;
            let lv = ((rv * 54 + gv * 183 + bv * 19) >> 8).min(255);
            r[rv] += 1;
            g[gv] += 1;
            b[bv] += 1;
            luma[lv] += 1;
        }
        // Ignore extreme bins 0 and 255 when auto-scaling so clipped edges don't flatten the graph.
        let mut peak = 1u32;
        for i in 2..254 {
            peak = peak.max(luma[i]).max(r[i]).max(g[i]).max(b[i]);
        }
        if peak <= 1 {
            for i in 0..256 {
                peak = peak.max(luma[i]).max(r[i]).max(g[i]).max(b[i]);
            }
        }
        Self { luma, r, g, b, scale_max: peak.max(1) as f32 }
    }
}

/// The histogram and the curve editor use the same channel colors in each theme.
pub(crate) fn channel_colors(mode: theme::ThemeMode) -> [Color32; 4] {
    let pal = theme::palette(mode);
    if mode == theme::ThemeMode::GlacierLight {
        [pal.text_primary, Color32::from_rgb(176, 43, 57), Color32::from_rgb(12, 111, 70), Color32::from_rgb(27, 89, 181)]
    } else {
        [pal.text_primary, Color32::from_rgb(255, 129, 132), Color32::from_rgb(100, 221, 154), Color32::from_rgb(114, 185, 255)]
    }
}

/// Compact RGB and luminance histogram with a shared vertical scale.
pub fn show(ui: &mut egui::Ui, hist: Option<&Histogram>, channels: &mut HistogramChannels) {
    let mode = theme::mode(ui.ctx());
    let pal = theme::palette(mode);
    let [luma, red, green, blue] = channel_colors(mode);
    ui.scope(|ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(theme::CONTROL_H);
            ui.add_space(crate::widgets::LABEL_INSET);
            ui.label(egui::RichText::new("直方图").size(13.0).color(pal.text_primary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = theme::GAP;
                channel_pill(ui, "B", "蓝色", &mut channels.blue, blue);
                channel_pill(ui, "G", "绿色", &mut channels.green, green);
                channel_pill(ui, "R", "红色", &mut channels.red, red);
                channel_pill(ui, "L", "亮度", &mut channels.luma, luma);
            });
        });
        let width = ui.available_width().max(120.0);
        let height = 84.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, theme::RADIUS, pal.histogram_bg);

        // 4x4 subtle reference grid
        let grid_stroke = Stroke::new(0.75_f32, pal.text_secondary.gamma_multiply(0.13));
        for k in 1..4 {
            let f = k as f32 / 4.0;
            let gx = rect.left() + rect.width() * f;
            let gy = rect.top() + rect.height() * f;
            painter.line_segment([Pos2::new(gx, rect.top()), Pos2::new(gx, rect.bottom())], grid_stroke);
            painter.line_segment([Pos2::new(rect.left(), gy), Pos2::new(rect.right(), gy)], grid_stroke);
        }

        if let Some(h) = hist {
            // Draw the translucent areas first, so no channel obscures another's outline.
            let plot = rect.shrink(3.0);
            let mut areas = egui::Mesh::default();
            let mut lines = Vec::with_capacity(4);
            for (visible, bins, color) in [
                (channels.luma, &h.luma, luma),
                (channels.red, &h.r, red),
                (channels.green, &h.g, green),
                (channels.blue, &h.b, blue),
            ] {
                if !visible {
                    continue;
                }
                let mut points = Vec::with_capacity(128);
                areas.reserve_vertices(256);
                areas.reserve_triangles(254);
                for (i, pair) in bins.chunks_exact(2).enumerate() {
                    let level = ((pair[0] + pair[1]) as f32 * 0.5 / h.scale_max).clamp(0.0, 1.0);
                    let x = plot.left() + i as f32 * plot.width() / 127.0;
                    let top = Pos2::new(x, plot.bottom() - level * plot.height());
                    points.push(top);
                    let j = areas.vertices.len() as u32;
                    areas.colored_vertex(top, color.gamma_multiply(0.22));
                    areas.colored_vertex(Pos2::new(x, plot.bottom()), color.gamma_multiply(0.055));
                    if i > 0 {
                        areas.add_triangle(j - 2, j, j - 1);
                        areas.add_triangle(j - 1, j, j + 1);
                    }
                }
                lines.push(egui::Shape::line(points, Stroke::new(1.1_f32, color.gamma_multiply(0.9))));
            }
            if lines.is_empty() {
                painter.text(rect.center(), egui::Align2::CENTER_CENTER, "请选择通道", egui::FontId::proportional(11.0), pal.text_muted);
            } else {
                painter.add(egui::Shape::mesh(areas));
                painter.extend(lines);
            }
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "打开图片后显示直方图",
                egui::FontId::proportional(11.0),
                pal.text_muted,
            );
        }
    });
}

fn channel_pill(ui: &mut egui::Ui, label: &str, name: &str, active: &mut bool, color: Color32) {
    let pal = theme::current(ui.ctx());
    let fill = if *active {
        color.gamma_multiply(0.12)
    } else {
        pal.glass_card_bg
    };
    let text_col = if *active { color } else { pal.text_muted };
    let btn = egui::Button::new(egui::RichText::new(label).size(11.0).monospace().strong().color(text_col))
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(theme::INNER_RADIUS))
        .min_size(Vec2::new(24.0, 20.0));
    let action = if *active { "隐藏" } else { "显示" };
    if ui.add(btn).on_hover_text(format!("{action}{name}通道")).clicked() {
        *active = !*active;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn histogram_counts_rgb_and_luma_bins_accurately() {
        let img = egui::ColorImage::new([4, 4], Color32::from_rgb(200, 100, 50));
        let h = Histogram::from_color_image(&img);
        assert_eq!(h.r[200], 16);
        assert_eq!(h.g[100], 16);
        assert_eq!(h.b[50], 16);
        let expected_luma = (200 * 54 + 100 * 183 + 50 * 19) >> 8;
        assert_eq!(h.luma[expected_luma], 16);
        assert!(h.scale_max >= 16.0);
    }
}
