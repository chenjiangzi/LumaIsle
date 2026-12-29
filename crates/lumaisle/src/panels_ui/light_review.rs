//! Compare only illumination changes on two frames with identical geometry.
use super::{egui, App, Arc, Color32, Pos2, Rect, Sense, Vec2};
use crate::{
    preview::{PreviewRequest, RenderSpec},
    runtime::ModelRegistry,
};
use lumacore::{
    engine::{Assets, Engine},
    image::ImageF,
    lighting::{
        self,
        review::{self, Check, Targets},
    },
};
use std::sync::mpsc::{self, Receiver, TryRecvError};

struct Pair {
    images: [Arc<ImageF>; 2],
    targets: Targets,
}
enum View {
    Loading(Receiver<Result<Pair, String>>),
    Ready {
        pair: Pair,
        textures: [egui::TextureHandle; 2],
        points: Vec<[usize; 2]>,
        zoom: bool,
    },
}

pub(crate) struct Review {
    spec: RenderSpec,
    view: View,
}

fn render(req: PreviewRequest) -> Result<Pair, String> {
    let models = ModelRegistry::global();
    let mut engine = Engine::new();
    let base = if req.crop.is_identity() {
        req.base
    } else {
        Arc::new(req.crop.apply(&req.base))
    };
    engine.set_source_arc(base);
    engine.set_liquify(req.liquify);
    engine.set_anchors(req.anchors);
    let assets = Assets {
        working_space:req.working_space,
        cube: req.cube,
        reference: req.reference,
        bg_model: models.bg_model.clone(),
        facemesh_model: models.facemesh_model.clone(),
        texture_model: models.texture_model.clone(),
        hair_model: models.hair_model.clone(),
    };
    let mut neutral = req.params.clone();
    let d = lumacore::params::Params::default();
    for key in [
        lighting::KEYS,
        lighting::FACE_KEYS,
        lighting::SPLIT_KEYS,
        lighting::MATCH_KEYS,
    ]
    .into_iter()
    .flatten()
    {
        neutral.set_f32(key, d.get_f32(key));
    }
    neutral.light_profile = None;
    let before = engine.render(&neutral, &assets, req.scale)?;
    let after = engine.render(&req.params, &assets, req.scale)?;
    let screen = |mut image:Arc<lumacore::image::ImageF>| -> Result<_,String>{
        if req.working_space!=lumacore::io::ColorSpace::Srgb {
            lumacore::working_rgb::convert(Arc::make_mut(&mut image),req.working_space,lumacore::io::ColorSpace::Srgb)?;
        }
        Ok(image)
    };
    let (before,after)=(screen(before)?,screen(after)?);
    let targets = review::targets(&before, req.anchors.map(|a| a.nose));
    Ok(Pair {
        images: [before, after],
        targets,
    })
}

impl App {
    pub(crate) fn start_light_review(&mut self) {
        let Some(photo) = self.photo() else {
            return;
        };
        let req = photo.build_preview_request(self.working_px);
        if self
            .light_review
            .as_ref()
            .is_some_and(|r| r.spec == req.spec)
        {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.light_review = Some(Review {
            spec: req.spec,
            view: View::Loading(rx),
        });
        std::thread::spawn(move || {
            let _ = tx.send(render(req));
        });
    }
    pub(crate) fn light_review_busy(&self) -> bool {
        self.light_review
            .as_ref()
            .is_some_and(|r| matches!(r.view, View::Loading(_)))
    }
    pub(crate) fn light_review_window(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.light_review.take() else {
            return;
        };
        if self
            .photo()
            .is_none_or(|p| p.current_spec(self.working_px) != state.spec)
        {
            self.status = "照片或编辑已改变，请重新复查光线".into();
            return;
        }
        if let View::Loading(rx) = &state.view {
            match rx.try_recv() {
                Err(TryRecvError::Disconnected) => {
                    self.status = "光线复查已中断".into();
                    return;
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(80))
                }
                Ok(Err(msg)) => {
                    self.status = format!("光线复查失败 · {msg}");
                    return;
                }
                Ok(Ok(pair)) => {
                    let textures = std::array::from_fn(|k| {
                        let img = &pair.images[k];
                        ctx.load_texture(
                            format!("lighting-review-{k}"),
                            egui::ColorImage::from_rgb([img.w, img.h], &img.to_u8()),
                            egui::TextureOptions::LINEAR,
                        )
                    });
                    let points = pair.targets.positions.clone();
                    let zoom = pair.targets.bounds.is_some();
                    state.view = View::Ready {
                        pair,
                        textures,
                        points,
                        zoom,
                    };
                }
            }
        }
        let mut open = true;
        let width = (ctx.screen_rect().width() - 68.).clamp(390., 820.);
        let height = (ctx.screen_rect().height() - 260.).clamp(112., 415.);
        egui::Window::new("光线复查")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_pos(ctx.screen_rect().center() - Vec2::new(width * 0.5, (height + 195.) * 0.5))
            .show(ctx, |ui| {
                ui.set_width(width);
                match &mut state.view {
                    View::Loading(_) => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("正在对齐两版预览…");
                        });
                    }
                    View::Ready {
                        pair,
                        textures,
                        points,
                        zoom,
                    } => show(ui, pair, textures, points, zoom, height),
                }
            });
        if open {
            self.light_review = Some(state);
        }
    }
}

fn show(
    ui: &mut egui::Ui,
    pair: &Pair,
    textures: &[egui::TextureHandle; 2],
    points: &mut Vec<[usize; 2]>,
    zoom: &mut bool,
    height: f32,
) {
    ui.horizontal_wrapped(|ui| {
        if pair.targets.bounds.is_some() {
            ui.selectable_value(zoom, true, "目标脸");
            ui.selectable_value(zoom, false, "全图");
        }
        if ui.small_button("重选三点").clicked() {
            points.clear();
        }
        if !pair.targets.positions.is_empty() && ui.small_button("恢复自动取点").clicked() {
            points.clone_from(&pair.targets.positions);
        }
        ui.weak("只对比光影调整，其他编辑保持一致。");
    });
    let img = &pair.images[0];
    let dims = Vec2::new(img.w as f32, img.h as f32);
    let mut uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.));
    if let Some([x, y, w, h]) = pair.targets.bounds.filter(|_| *zoom) {
        let edge = (dims.x * w).max(dims.y * h) * 1.36;
        let size = Vec2::new((edge / dims.x).min(1.), (edge / dims.y).min(1.));
        let min = Pos2::new(
            (x + w * 0.5 - size.x * 0.5).clamp(0., 1. - size.x),
            (y + h * 0.5 - size.y * 0.5).clamp(0., 1. - size.y),
        );
        uv = Rect::from_min_size(min, size);
    }
    let width = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
    ui.horizontal(|ui| {
        for (k, tex) in textures.iter().enumerate() {
            let (canvas, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
            let shown = dims * uv.size();
            let r = Rect::from_center_size(
                canvas.center(),
                shown * (width / shown.x).min(height / shown.y),
            );
            let painter = ui.painter();
            painter.rect_filled(canvas, 6., Color32::from_gray(19));
            painter.image(tex.id(), r, uv, Color32::WHITE);
            let badge = Rect::from_min_size(canvas.min + Vec2::splat(7.), Vec2::new(90., 23.));
            painter.rect_filled(badge, 5., Color32::from_black_alpha(175));
            painter.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                ["关闭光影", "当前效果"][k],
                egui::FontId::proportional(12.),
                Color32::WHITE,
            );
            if let Some(pos) = resp
                .interact_pointer_pos()
                .filter(|pos| resp.clicked() && r.contains(*pos) && !badge.contains(*pos))
            {
                let sample = (uv.min.to_vec2() + (pos - r.min) / r.size() * uv.size()) * dims;
                let click = [
                    (sample.x as usize).min(img.w - 1),
                    (sample.y as usize).min(img.h - 1),
                ];
                if points.len() >= 3 {
                    points.clear();
                }
                if !points.contains(&click) {
                    points.push(click);
                }
            }
            for (i, [x, y]) in points.iter().enumerate() {
                let point = Pos2::new((*x as f32 + 0.5) / dims.x, (*y as f32 + 0.5) / dims.y);
                if !uv.contains(point) {
                    continue;
                }
                let pos = r.min + (point - uv.min) / uv.size() * r.size();
                let size = (pair.targets.radius as f32 * r.width() / shown.x).max(4.);
                painter.circle_stroke(
                    pos,
                    size,
                    egui::Stroke::new(2.5_f32, Color32::from_black_alpha(170)),
                );
                painter.circle_stroke(pos, size, egui::Stroke::new(1.2_f32, Color32::WHITE));
                let tag = pos + Vec2::new(size + 7., -size - 7.);
                painter.circle_filled(tag, 8., Color32::from_black_alpha(180));
                painter.text(
                    tag,
                    egui::Align2::CENTER_CENTER,
                    (i + 1).to_string(),
                    egui::FontId::monospace(11.),
                    Color32::WHITE,
                );
            }
        }
    });
    ui.add_space(3.);
    if points.len() != 3 {
        ui.label(format!(
            "已选 {} / 3 处。在任一张图上依次点亮面、中间调、暗面，尽量选择同一材质。",
            points.len()
        ));
        return;
    }
    let measurements = std::array::from_fn(|i| {
        std::array::from_fn(|k| review::patch(&pair.images[k], points[i], pair.targets.radius))
    });
    ui.horizontal_wrapped(|ui| {
        ui.weak("明度 L*");
        for (i, [a, b]) in measurements.iter().enumerate() {
            ui.label(format!("  {}   {:.1} → {:.1}   ", i + 1, a.lstar, b.lstar));
        }
    });
    let (warn, text) = match review::contrast(measurements) {
        Check::Compressed => (
            true,
            "亮暗间距缩小，注意面部是否变平。可减弱对应分区的补光。",
        ),
        Check::Reversed => (true, "亮暗次序发生反转，请检查光向与补光强度。"),
        Check::Uncertain => (true, "采样反差小、临近通道极限或跨越纹理，请换点复核。"),
        Check::Stable => (false, "三处采样未发现明显的明暗压缩，仍需检查肤质和发丝。"),
    };
    if warn {
        ui.colored_label(ui.visuals().warn_fg_color, text);
    } else {
        ui.label(text);
    }
    ui.weak("在任一图上点击可重新取点。采样使用同位置预览，不能代替原尺寸检查。");
}
