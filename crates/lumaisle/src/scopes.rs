//! Scopes and clipping use the exact quantized preview accepted by the canvas.
//! A single cached result is retained for the active frame, never exported.
use crate::{gui::App, preview::RenderSpec};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

const W: usize = 288;
const H: usize = 160;
#[derive(Default)]
pub(crate) struct Scopes {
    pub open: bool,
    mode: usize,
    skin: bool,
    clipping: bool,
    frame: Option<RenderSpec>,
    texture: Option<egui::TextureHandle>,
    overlay: Option<egui::TextureHandle>,
    counts: [f32; 2],
    last: Option<std::sync::Arc<egui::ColorImage>>,
    region: Option<Region>,
    measured: Option<Region>,
}
#[derive(Clone, Copy, PartialEq, Debug)]
struct Region {
    center: [f32; 2],
    size: u8,
}
impl Default for Region {
    fn default() -> Self {
        Self {
            center: [0.5, 0.5],
            size: 25,
        }
    }
}
impl Region {
    fn bounds(self, [w, h]: [usize; 2]) -> [usize; 4] {
        let span = |n: usize, v: f32| {
            let s = (n * self.size as usize / 100).clamp(1, n);
            let i = ((v * n as f32).round() as usize)
                .saturating_sub(s / 2)
                .min(n - s);
            (i, s)
        };
        let (x, r) = span(w, self.center[0]);
        let (y, b) = span(h, self.center[1]);
        [x, y, r, b]
    }
    fn pixels(self, src: &egui::ColorImage) -> egui::ColorImage {
        let [x, y, w, h] = self.bounds(src.size);
        let mut pixels = Vec::with_capacity(w * h);
        for line in src.pixels.chunks_exact(src.width()).skip(y).take(h) {
            pixels.extend_from_slice(&line[x..x + w]);
        }
        egui::ColorImage {
            size: [w, h],
            pixels,
        }
    }
    fn on(self, rect: Rect, dims: [usize; 2]) -> Rect {
        let [x, y, w, h] = self.bounds(dims);
        let dx = rect.width() / dims[0] as f32;
        let dy = rect.height() / dims[1] as f32;
        Rect::from_min_size(
            rect.min + egui::vec2(x as f32 * dx, y as f32 * dy),
            egui::vec2(w as f32 * dx, h as f32 * dy),
        )
    }
}

fn flags(c: Color32) -> (bool, bool) {
    (
        c.r().max(c.g()).max(c.b()) >= 254,
        c.r().max(c.g()).max(c.b()) <= 2,
    )
}
fn polar([r, g, b]: [f32; 3]) -> (f32, f32) {
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    ((b - y) / 1.8556, (r - y) / 1.5748)
}
fn samples(p: &egui::ColorImage, mode: usize) -> (egui::ColorImage, [f32; 2]) {
    let [w, h] = p.size;
    let rows = if mode == 0 { W } else { H };
    let mut bins = vec![[0u32; 4]; W * rows];
    let mut counts = [0usize; 2];
    for (i, c) in p.pixels.iter().copied().enumerate() {
        let (hi, lo) = flags(c);
        counts[0] += hi as usize;
        counts[1] += lo as usize;
        let rgb = [c.r(), c.g(), c.b()];
        let [r, g, b] = rgb.map(|x| x as f32 / 255.);
        let pos = |v: f32, max: usize| (v.clamp(0., 1.) * (max - 1) as f32).round() as usize;
        let column = (i % w) as f32 / (w.saturating_sub(1).max(1) as f32);
        if mode == 0 {
            let (u, v) = polar([r, g, b]);
            let cell = &mut bins[pos(0.5 - v * 0.85, W) * W + pos(0.5 + u * 0.85, W)];
            for j in 0..3 {
                cell[j] += u32::from(rgb[j]);
            }
            cell[3] += 1;
        } else if mode == 1 {
            let cell =
                &mut bins[pos(1. - (0.2126 * r + 0.7152 * g + 0.0722 * b), H) * W + pos(column, W)];
            cell[3] += 1;
        } else {
            for (j, v) in [r, g, b].into_iter().enumerate() {
                let x = if mode == 2 {
                    pos(column, W)
                } else {
                    j * W / 3 + pos(column, W / 3)
                };
                bins[pos(1. - v, H) * W + x][j] += 1;
            }
        }
    }
    let size = (w * h).max(1) as f32;
    let density =
        |count: u32| (1. - (-((count as f32 * 24000. / size).sqrt()) * 1.8).exp()).clamp(0., 1.);
    let mut image = egui::ColorImage::new([W, rows], Color32::from_rgb(15, 18, 23));
    for (pixel, cell) in image.pixels.iter_mut().zip(bins) {
        let n = cell[3];
        let colour = if mode == 0 && n > 0 {
            let brightness = cell[..3].iter().copied().max().unwrap_or(1).max(1) as f32;
            [0, 1, 2].map(|c| (density(n) * (45. + 207. * cell[c] as f32 / brightness)) as u8)
        } else if mode == 1 {
            [168., 240., 223.].map(|v| (density(n) * v) as u8)
        } else if mode >= 2 {
            [0, 1, 2].map(|k| (density(cell[k]) * 237.) as u8)
        } else {
            [0; 3]
        };
        *pixel = Color32::from_rgb(
            colour[0].saturating_add(14),
            colour[1].saturating_add(16),
            colour[2].saturating_add(21),
        );
    }
    (image, counts.map(|x| x as f32 * 100. / size))
}

impl Scopes {
    pub fn set_panel(&mut self, panel: Option<&str>) {
        self.open = matches!(panel, Some("示波器" | "波形" | "分量"));
        self.mode = match panel {
            Some("波形") => 2,
            Some("分量") => 3,
            _ => 0,
        };
    }
    pub fn ingest(&mut self, ctx: &egui::Context, frame: RenderSpec, image: &egui::ColorImage) {
        self.overlay = None;
        if !self.open {
            self.texture = None;
            self.frame = None;
            self.last = None;
            return;
        }
        let shared = std::sync::Arc::new(image.clone());
        self.last = Some(shared.clone());
        self.frame = Some(frame);
        self.refresh(ctx, &shared);
    }
    fn refresh(&mut self, ctx: &egui::Context, full: &egui::ColorImage) {
        if full.width() == 0 || full.height() == 0 {
            return;
        }
        let part = self.region.map(|region| region.pixels(full));
        self.measured = self.region;
        let image = part.as_ref().unwrap_or(full);
        let (pixels, counts) = samples(image, self.mode);
        self.counts = counts;
        self.texture = Some(ctx.load_texture("scopes", pixels, egui::TextureOptions::LINEAR));
        self.overlay = None;
        if self.clipping {
            let mut mask = egui::ColorImage::new(image.size, Color32::TRANSPARENT);
            for (dst, src) in mask.pixels.iter_mut().zip(&image.pixels) {
                match flags(*src) {
                    (true, _) => *dst = Color32::from_rgba_unmultiplied(255, 38, 30, 185),
                    (_, true) => *dst = Color32::from_rgba_unmultiplied(21, 113, 255, 185),
                    _ => {}
                }
            }
            self.overlay =
                Some(ctx.load_texture("preview-clipping", mask, egui::TextureOptions::NEAREST));
        }
    }
    pub fn paint(&self, painter: &egui::Painter, target: Rect, spec: Option<RenderSpec>) {
        if self.open && self.frame == spec && spec.is_some() {
            let target = match (self.measured, self.last.as_ref()) {
                (Some(r), Some(img)) => {
                    let roi = r.on(target, img.size);
                    painter.rect_stroke(
                        roi,
                        2.,
                        Stroke::new(2.0_f32, Color32::from_black_alpha(136)),
                        egui::StrokeKind::Outside,
                    );
                    painter.rect_stroke(
                        roi,
                        2.,
                        Stroke::new(1.2_f32, Color32::WHITE),
                        egui::StrokeKind::Inside,
                    );
                    roi
                }
                _ => target,
            };
            if let Some(t) = &self.overlay {
                painter.image(
                    t.id(),
                    target,
                    Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                    Color32::WHITE,
                );
            }
        }
    }
    fn grid(&self, painter: &egui::Painter, rect: Rect) {
        let faint = Stroke::new(0.7_f32, Color32::from_white_alpha(62));
        let line = |a, b| {
            painter.line_segment([a, b], faint);
        };
        if self.mode == 0 {
            let c = rect.center();
            for r in [0.15, 0.30, 0.425] {
                painter.circle_stroke(c, rect.width() * r, faint);
            }
            line(rect.center_top(), rect.center_bottom());
            line(rect.left_center(), rect.right_center());
            for (p, l) in [
                ([1., 0., 0.], "R"),
                ([0., 1., 0.], "G"),
                ([0., 0., 1.], "B"),
                ([1., 1., 0.], "Y"),
                ([0., 1., 1.], "C"),
                ([1., 0., 1.], "M"),
            ] {
                let (u, v) = polar(p);
                let pt = c + Vec2::new(u, -v) * rect.width() * 0.85;
                painter.text(
                    pt,
                    egui::Align2::CENTER_CENTER,
                    l,
                    egui::FontId::monospace(11.),
                    Color32::LIGHT_GRAY,
                );
            }
            if self.skin {
                painter.line_segment(
                    [c, c + Vec2::new(-0.50, -0.866) * rect.width() * 0.47],
                    Stroke::new(1.25_f32, Color32::from_rgb(247, 184, 139)),
                );
            }
        } else {
            for k in 0..=4 {
                let y = rect.top() + k as f32 / 4. * rect.height();
                line(egui::pos2(rect.left(), y), egui::pos2(rect.right(), y));
            }
            if self.mode == 3 {
                for k in 1..=2 {
                    let x = rect.left() + k as f32 * rect.width() / 3.;
                    line(egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom()));
                }
            }
        }
    }
}
impl App {
    pub(crate) fn scopes_panel(&mut self, ui: &mut egui::Ui) {
        if !self.scopes.open {
            return;
        }
        let spec = self.photo().and_then(|p| p.rendered_spec);
        let miniature = self
            .photo()
            .and_then(|p| p.texture.as_ref())
            .map(|t| (t.id(), t.size()));
        let panel = &mut self.scopes;
        let old = (panel.mode, panel.clipping, panel.region);
        ui.horizontal_wrapped(|ui| {
            for (i, label) in ["矢量", "亮度", "RGB", "分量"].into_iter().enumerate() {
                ui.selectable_value(&mut panel.mode, i, label);
            }
        });
        ui.horizontal(|ui| {
            let mut active = panel.region.is_some();
            if ui
                .checkbox(&mut active, "局部")
                .on_hover_text("在缩略图上点击或拖动取样框，统计与警告仅限框内")
                .changed()
            {
                panel.region = active.then(Region::default);
            }
            if let Some(region) = &mut panel.region {
                ui.add(egui::Slider::new(&mut region.size, 3..=90).suffix("%"));
            }
        });
        if let (Some(area), Some((id, dims))) = (&mut panel.region, miniature) {
            let scale = (ui.available_width() / dims[0] as f32).min(125. / dims[1] as f32);
            let (r, response) = ui.allocate_exact_size(
                egui::vec2(dims[0] as f32 * scale, dims[1] as f32 * scale),
                egui::Sense::click_and_drag(),
            );
            if let Some(pointer) = response
                .interact_pointer_pos()
                .filter(|_| response.clicked() || response.dragged())
            {
                let at = (pointer - r.min) / r.size();
                area.center = [at.x.clamp(0., 1.), at.y.clamp(0., 1.)]
            }
            let pen = ui.painter_at(r);
            pen.image(
                id,
                r,
                Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::WHITE,
            );
            pen.rect_stroke(
                area.on(r, dims),
                2.,
                Stroke::new(1.5_f32, Color32::WHITE),
                egui::StrokeKind::Inside,
            );
        }
        if let Some(tex) = panel.texture.as_ref().filter(|_| panel.frame == spec) {
            let width = ui
                .available_width()
                .min(290.)
                .min((ui.ctx().screen_rect().height() - 392.).max(154.));
            let (r, _) = ui.allocate_exact_size(
                Vec2::new(width, width * tex.size_vec2().y / tex.size_vec2().x),
                egui::Sense::hover(),
            );
            let p = ui.painter_at(r);
            p.image(
                tex.id(),
                r,
                Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::WHITE,
            );
            panel.grid(&p, r);
            ui.small(format!(
                "高光 {:.2}%    暗部 {:.2}%",
                panel.counts[0], panel.counts[1]
            ))
            .on_hover_text("预览图统计。任一通道 ≥ 254 为高光警告，全部通道 ≤ 2 为暗部警告。");
        } else {
            ui.weak("等待预览更新…");
        }
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut panel.clipping, "红蓝警告");
            if panel.mode == 0 {
                ui.checkbox(&mut panel.skin, "肤色参考线")
                    .on_hover_text("仅作色相参考。保留环境色和不同肤色的自然差异。");
            }
        });
        if old != (panel.mode, panel.clipping, panel.region) {
            if let Some(image) = panel.last.clone().filter(|_| panel.frame == spec) {
                panel.refresh(ui.ctx(), &image);
                ui.ctx().request_repaint();
            } else {
                panel.frame = None;
                panel.texture = None;
                panel.overlay = None;
            }
        }
        if spec.is_some() && panel.frame != spec {
            if let Some(p) = self.photos.get_mut(self.current) {
                p.rendered_spec = None;
                p.submitted_spec = None;
            }
            ui.ctx().request_repaint();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn region_clamps_at_image_edges_and_excludes_outside_highlights() {
        let mut image = egui::ColorImage::new([8, 4], Color32::from_gray(126));
        image.pixels[0] = Color32::WHITE;
        let mut area = Region {
            center: [1., 1.],
            size: 50,
        };
        assert_eq!(area.bounds(image.size), [4, 2, 4, 2]);
        assert_eq!(samples(&area.pixels(&image), 0).1, [0., 0.]);
        area.center = [0., 0.];
        assert_eq!(samples(&area.pixels(&image), 3).1, [12.5, 0.]);
        assert_eq!(area.bounds([1, 1]), [0, 0, 1, 1]);
    }
    #[test]
    fn scopes_report_black_white_and_neutral_vector() {
        let mut image = egui::ColorImage::new([3, 1], Color32::BLACK);
        image.pixels[1] = Color32::WHITE;
        image.pixels[2] = Color32::from_rgb(255, 3, 2);
        for mode in 0..4 {
            let (plot, percent) = samples(&image, mode);
            assert!((percent[0] - 66.6667).abs() < 0.001 && (percent[1] - 33.3333).abs() < 0.001);
            assert!(plot.pixels.iter().any(|p| p.r() > 100 || p.g() > 100));
        }
        let (u, v) = polar([0.55; 3]);
        assert!(u.abs() + v.abs() < 1e-6);
        let (u, v) = polar([1., 0., 0.]);
        assert!(u < 0. && v > 0.);
    }
}
