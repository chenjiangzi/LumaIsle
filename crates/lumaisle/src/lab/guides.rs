//! Fit the same inverse perspective transform as Crop::rectify using drawn line pairs.
//! A single line yields only a rotation. Convergence needs two separated parallels.
use crate::{
    gui::App,
    preview::{PreviewFrame, RenderSpec},
};
use eframe::egui::{self, Color32, Pos2, Vec2};
use lumacore::crop::Crop;

#[derive(Clone, Copy)]
struct Guide {
    a: Pos2,
    b: Pos2,
    vertical: bool,
}

#[derive(Default)]
pub(super) struct Editor {
    input: Option<(RenderSpec, egui::TextureHandle)>,
    lines: Vec<Guide>,
    anchor: Option<Pos2>,
    vertical: bool,
    error: String,
}

fn fit(lines: &[Guide], aspect: f32) -> Result<[f32; 3], String> {
    if lines.is_empty() || lines.len() > 4 || !(0.025..=40.).contains(&aspect) {
        return Err("需要 1 至 4 条有效参照线".into());
    }
    let centered = |p: Pos2| Vec2::new((p.x - 0.5) * 2. * aspect, 2. * p.y - 1.);
    let mut equations = vec![];
    let mut bounds = [[f32::INFINITY, f32::NEG_INFINITY]; 2];
    let mut count = [0usize; 2];
    for l in lines {
        let (a, b) = (centered(l.a), centered(l.b));
        let d = b - a;
        let idx = usize::from(l.vertical);
        let (u, v, c) = if l.vertical {
            (-d.y, d.x, a.x * b.y - a.y * b.x)
        } else {
            (d.x, d.y, (a.y * b.x - a.x * b.y) / aspect)
        };
        if d.length() < 0.14 * aspect.min(1.) || v.abs() > u.abs() {
            return Err("请沿实际轮廓画长线，并核对水平或竖直方向".into());
        }
        let pivot = c / u;
        bounds[idx][0] = bounds[idx][0].min(pivot);
        bounds[idx][1] = bounds[idx][1].max(pivot);
        count[idx] += 1;
        equations.push((idx, u / d.length(), v / d.length(), c / d.length()));
    }
    for i in 0..2 {
        if count[i] > 1
            && bounds[i][1] - bounds[i][0] < 0.18 * (if i == 0 { 1. / aspect } else { aspect })
        {
            return Err("同向参照线距离太近，请分别沿画面两侧取线".into());
        }
    }
    let mut best = ([0.; 3], f32::INFINITY);
    for j in -4500..=4500 {
        let angle = j as f32 * 0.01;
        let (sin, cos) = angle.to_radians().sin_cos();
        let mut num = [0.; 2];
        let mut den = [0.; 2];
        for &(k, u, v, c) in &equations {
            num[k] -= (u * sin + v * cos) * c;
            den[k] += c * c;
        }
        let skew = [0, 1].map(|k| {
            if count[k] > 1 {
                (num[k] / den[k].max(1e-10)).clamp(-0.3, 0.3)
            } else {
                0.
            }
        });
        let score = equations
            .iter()
            .map(|&(k, u, v, c)| (u * sin + v * cos + skew[k] * c).powi(2))
            .sum::<f32>();
        if score < best.1 {
            best = ([skew[0] / 0.003, skew[1] / 0.003, angle], score);
        }
    }
    if best.1 > 0.002 * lines.len() as f32 {
        return Err("参照线不一致或超出校正范围，未应用".into());
    }
    Ok(best.0)
}

impl Editor {
    pub(super) fn draw(
        &mut self,
        app: &mut App,
        ui: &mut egui::Ui,
    ) -> Result<Option<[f32; 3]>, String> {
        let p = app.photo().ok_or("请先打开照片")?;
        if p.raw_pending() {
            return Err("请等待显影完成".into());
        }
        let spec = p.current_spec(app.working_px);
        if self.input.as_ref().is_none_or(|v| v.0 != spec) {
            let original = Crop {
                geometry: [0.; 3],
                ..p.crop
            };
            let base = original.apply(&p.base).fit_within(1100);
            let tex = ui.ctx().load_texture(
                "guided-upright",
                PreviewFrame::from_working(&base,p.developed.working_space)?.into_color_image(),
                egui::TextureOptions::LINEAR,
            );
            self.input = Some((spec, tex));
            self.lines.clear();
            self.anchor = None;
            self.error.clear();
        }
        let (_, tex) = self.input.as_ref().unwrap();
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.vertical, false, "水平参照");
            ui.selectable_value(&mut self.vertical, true, "竖直参照");
            if ui.small_button("撤回一条").clicked() {
                self.lines.pop();
                self.error.clear();
            }
            if ui.small_button("重画").clicked() {
                self.lines.clear();
                self.error.clear();
            }
        });
        ui.small("在下图沿轮廓拖线。一条校直，分开画两条同向线可校正汇聚。沿用当前裁切和镜头校正，替换原透视参数。");
        let size = tex.size_vec2();
        let fit = (ui.available_width() / size.x)
            .min((ui.ctx().screen_rect().height() * 0.4).max(152.) / size.y);
        let (r, response) = ui.allocate_exact_size(size * fit, egui::Sense::drag());
        let pointer = |p: Pos2| {
            Pos2::new(
                ((p.x - r.min.x) / r.width()).clamp(0., 1.),
                ((p.y - r.min.y) / r.height()).clamp(0., 1.),
            )
        };
        if response.drag_started() && self.lines.len() < 4 {
            self.anchor = ui.input(|i| i.pointer.press_origin()).map(pointer);
        }
        let active = self
            .anchor
            .zip(response.interact_pointer_pos().map(pointer))
            .map(|(a, b)| Guide {
                a,
                b,
                vertical: self.vertical,
            });
        if response.drag_stopped() {
            if let Some(line) = active {
                self.lines.push(line);
                self.error.clear();
            }
            self.anchor = None;
        }
        let pen = ui.painter_at(r);
        pen.image(
            tex.id(),
            r,
            egui::Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
            Color32::WHITE,
        );
        for guide in self.lines.iter().copied().chain(active) {
            let color = if guide.vertical {
                Color32::from_rgb(66, 207, 255)
            } else {
                Color32::from_rgb(255, 196, 75)
            };
            let line = [guide.a, guide.b].map(|pt| r.min + pt.to_vec2() * r.size());
            pen.line_segment(line, (3.5, Color32::BLACK));
            pen.line_segment(line, (1.8, color));
            for p in line {
                pen.circle_filled(p, 3.6, color);
            }
        }
        if ui
            .add_enabled(
                !self.lines.is_empty(),
                egui::Button::new(format!("应用引导校正   {} / 4", self.lines.len())),
            )
            .clicked()
        {
            match fit_lines(&self.lines, size) {
                Ok(v) => return Ok(Some(v)),
                Err(e) => self.error = e,
            }
        }
        if !self.error.is_empty() {
            ui.label(&self.error);
        }
        Ok(None)
    }
}
fn fit_lines(lines: &[Guide], size: Vec2) -> Result<[f32; 3], String> {
    fit(lines, (size.x - 1.).max(1.) / (size.y - 1.).max(1.))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn measured_lines_invert_roll_and_converging_sides() {
        let g = Guide {
            a: Pos2::new(0.1, 0.41),
            b: Pos2::new(0.9, 0.49),
            vertical: false,
        };
        let simple = fit(&[g], 1.).unwrap();
        assert!((simple[2] + 5.71).abs() < 0.02);
        assert!(fit(&[g, g], 1.).is_err());
        for aspect in [0.66, 1., 1.5] {
            let (s, c) = (3.7f32).to_radians().sin_cos();
            let warp = |x: f32, y: f32| {
                let d = 1.25 + 0.12 * x - 0.06 * y;
                Pos2::new(
                    0.5 + 0.5 * (c * x * aspect + s * y) / aspect / d,
                    0.5 + 0.5 * (c * y - s * x * aspect) / d,
                )
            };
            let mut guides = vec![];
            for v in [-0.6, 0.6] {
                guides.push(Guide {
                    a: warp(v, -0.6),
                    b: warp(v, 0.6),
                    vertical: true,
                });
                guides.push(Guide {
                    a: warp(-0.6, v),
                    b: warp(0.6, v),
                    vertical: false,
                });
            }
            let actual = fit(&guides, aspect).unwrap();
            for (a, b) in actual.into_iter().zip([40., -20., 3.7]) {
                assert!((a - b).abs() < 0.2, "{actual:?}");
            }
        }
    }
}
