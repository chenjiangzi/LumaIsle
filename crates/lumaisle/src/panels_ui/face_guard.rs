//! Draw a per-person protection mask without taking over the main canvas.
use crate::gui::Photo;
use eframe::egui::{self, Color32, Id, Pos2, Sense, Stroke, Vec2};
use lumacore::{
    local::BrushStroke,
    people::{
        protection::{Mask, View},
        FaceEdit,
    },
};

#[derive(Clone)]
struct Paint {
    erase: bool,
    size: f32,
    feather: f32,
    stroke: Option<BrushStroke>,
}
impl Default for Paint {
    fn default() -> Self {
        Self {
            erase: false,
            size: 5.,
            feather: 35.,
            stroke: None,
        }
    }
}

fn texture(ui: &egui::Ui, key: Id, photo: &Photo, edit: &FaceEdit) -> Option<egui::TextureHandle> {
    let cache = Id::new("per-person-protection");
    if let Some((_, tex)) = ui
        .ctx()
        .data(|d| d.get_temp::<(Id, egui::TextureHandle)>(cache))
        .filter(|(id, _)| *id == key)
    {
        return Some(tex);
    }
    let frame = if photo.crop.is_identity() {
        photo.base.fit_within(2200)
    } else {
        photo.crop.apply(&photo.base.fit_within(2200))
    };
    let view = View::for_frame(frame.w, frame.h, edit.bbox)?;
    let patch = view.patch(&frame).fit_within(640);
    let mut picture = egui::ColorImage::from_rgb([patch.w, patch.h], &patch.to_u8());
    if !edit.shield.is_empty() {
        let mask = Mask::new(
            View {
                left: 0,
                top: 0,
                width: patch.w,
                height: patch.h,
            },
            &edit.shield,
        );
        for (i, p) in picture.pixels.iter_mut().enumerate() {
            let weight = 0.53 * mask.amount(i % patch.w, i / patch.w);
            let f = |a: u8, b: f32| ((1. - weight) * a as f32 + weight * b).round() as u8;
            *p = Color32::from_rgb(f(p.r(), 250.), f(p.g(), 64.), f(p.b(), 99.));
        }
    }
    let tex = ui
        .ctx()
        .load_texture("face-guard", picture, egui::TextureOptions::LINEAR);
    ui.ctx()
        .data_mut(|d| d.insert_temp(cache, (key, tex.clone())));
    Some(tex)
}

pub(super) fn editor(ui: &mut egui::Ui, photo: &Photo, edit: &mut FaceEdit, reveal: bool) -> bool {
    let tag = ui.id().with((
        "individual-shield",
        photo.id.0,
        photo.crop_rev,
        photo.source_rev,
        edit.bbox.map(f32::to_bits),
    ));
    let mut changed = false;
    let title = if edit.shield.is_empty() {
        "手绘保护区".to_owned()
    } else {
        format!("手绘保护区 · {} 笔", edit.shield.len())
    };
    egui::CollapsingHeader::new(title)
        .id_salt(tag.with(reveal))
        .default_open(reveal)
        .show(ui, |ui| {
            ui.small("在人物原片上涂红需要保留的区域。保护只影响此人的精修，不会同步到其他照片。");
            let paint_key = tag.with("shield-brush");
            let mut brush = ui
                .ctx()
                .data(|d| d.get_temp::<Paint>(paint_key))
                .unwrap_or_default();
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut brush.erase, false, "保护");
                ui.selectable_value(&mut brush.erase, true, "擦除");
                if ui
                    .add_enabled(!edit.shield.is_empty(), egui::Button::new("退一笔"))
                    .clicked()
                {
                    edit.shield.pop();
                    brush.stroke = None;
                    changed = true;
                }
                if ui
                    .add_enabled(!edit.shield.is_empty(), egui::Button::new("清空"))
                    .clicked()
                {
                    edit.shield.clear();
                    brush.stroke = None;
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("半径");
                ui.add(
                    egui::DragValue::new(&mut brush.size)
                        .range(0.5..=24.)
                        .speed(0.12)
                        .suffix("%"),
                );
                ui.label("羽化");
                ui.add(
                    egui::DragValue::new(&mut brush.feather)
                        .range(0.0..=100.)
                        .suffix("%"),
                );
            });
            let image_id = tag.with((photo.recipe_gen, edit.shield.len()));
            let Some(tex) = texture(ui, image_id, photo, edit) else {
                ui.weak("请重选人物");
                return;
            };
            let size = tex.size_vec2();
            let factor = (ui.available_width() / size.x).min(330. / size.y).max(0.01);
            let target = size * factor;
            let response = ui.add(
                egui::Image::new(&tex)
                    .fit_to_exact_size(target)
                    .corner_radius(6)
                    .sense(Sense::click_and_drag()),
            );
            let rect = response.rect;
            #[cfg(test)]
            ui.ctx()
                .data_mut(|d| d.insert_temp(Id::new("shield-test"), rect));
            let start = response.drag_started() || response.clicked();
            let finish = response.drag_stopped() || response.clicked();
            let pixel =
                |point: [f32; 2]| rect.min + Vec2::new(point[0], point[1]) * rect.size() * 0.01;
            if start && (!brush.erase || !edit.shield.is_empty()) {
                brush.stroke = Some(BrushStroke {
                    points: vec![],
                    radius: brush.size,
                    feather: brush.feather,
                    erase: brush.erase,
                });
            }
            let origin = ui.input(|i| i.pointer.press_origin());
            if let Some(line) = &mut brush.stroke {
                for pos in [origin.filter(|_| start), response.interact_pointer_pos()]
                    .into_iter()
                    .flatten()
                {
                    if !rect.contains(pos) {
                        continue;
                    }
                    if line
                        .points
                        .last()
                        .is_some_and(|&last| pixel(last).distance(pos) < 0.5)
                    {
                        continue;
                    }
                    let uv = (pos - rect.min) / rect.size() * 100.;
                    line.points.push([uv.x, uv.y]);
                }
                let painter = ui.painter().with_clip_rect(rect);
                let color = if line.erase {
                    Color32::from_white_alpha(172)
                } else {
                    Color32::from_rgba_unmultiplied(250, 55, 90, 149)
                };
                let radius = line.radius * rect.width().min(rect.height()) * 0.01;
                for pair in line.points.windows(2) {
                    painter.line_segment(
                        [pixel(pair[0]), pixel(pair[1])],
                        Stroke::new(radius * 2., color),
                    );
                }
            }
            if finish {
                if let Some(stroke) = brush.stroke.take().filter(|s| !s.points.is_empty()) {
                    edit.shield.push(stroke);
                    changed = true;
                }
            } else if !ui.input(|i| i.pointer.primary_down()) {
                brush.stroke = None;
            }
            if let Some(Pos2 { x, y }) = response.hover_pos() {
                let radius = brush.size * rect.width().min(rect.height()) * 0.01;
                let painter = ui.painter().with_clip_rect(rect);
                painter.circle_stroke(egui::pos2(x, y), radius, Stroke::new(2_f32, Color32::BLACK));
                painter.circle_stroke(egui::pos2(x, y), radius, Stroke::new(1_f32, Color32::WHITE));
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
            if changed {
                ui.ctx().request_repaint();
            }
            ui.ctx().data_mut(|d| d.insert_temp(paint_key, brush));
        });
    changed
}
