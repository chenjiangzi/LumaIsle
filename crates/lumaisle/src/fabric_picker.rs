//! A colour sample is local to this window. A project receives only RGB and
//! the blend amount. No reference paths or images are added to an upload.
use crate::gui::Photo;
use eframe::egui::{self, Color32, ColorImage, Id, TextureHandle, Ui};
use lumacore::studio::Fabric;
use std::sync::Arc;

pub(crate) enum Source<'a> {
    Photos(&'a [Photo], usize),
    Outfit(Option<(&'a ColorImage, &'a mut Option<TextureHandle>)>),
}

fn sample(frame: &ColorImage, uv: [f32; 2]) -> [u8; 3] {
    let [w, h] = frame.size;
    if w == 0 || h == 0 {
        return [0; 3];
    }
    let x = ((uv[0] * w as f32) as usize).min(w - 1);
    let y = ((uv[1] * h as f32) as usize).min(h - 1);
    // A median suppresses isolated specular threads, embroidery and noise.
    let radius = (w.min(h) / 100).clamp(1, 7);
    let mut rgb = [Vec::new(), Vec::new(), Vec::new()];
    for v in y.saturating_sub(radius)..=(y + radius).min(h - 1) {
        for u in x.saturating_sub(radius)..=(x + radius).min(w - 1) {
            let px = frame[(u, v)].to_array();
            for c in 0..3 {
                rgb[c].push(px[c]);
            }
        }
    }
    rgb.map(|mut values| {
        let n = values.len() / 2;
        *values.select_nth_unstable(n).1
    })
}

#[derive(Clone)]
struct Preview {
    tag: Id,
    frame: Arc<ColorImage>,
    texture: TextureHandle,
}

fn draw(ui: &mut Ui, frame: &ColorImage, texture: &TextureHandle) -> Option<[u8; 3]> {
    let size = texture.size_vec2();
    let scale = (ui.available_width() / size.x).min(232. / size.y).max(0.01);
    let response = ui
        .add(
            egui::Image::new(texture)
                .fit_to_exact_size(size * scale)
                .corner_radius(6)
                .sense(egui::Sense::click()),
        )
        .on_hover_cursor(egui::CursorIcon::Crosshair);
    #[cfg(test)]
    ui.ctx()
        .data_mut(|d| d.insert_temp(Id::new("cloth-reference-rect"), response.rect));
    let pos = response
        .interact_pointer_pos()
        .or_else(|| response.hover_pos())?;
    if !response.rect.contains(pos) {
        return None;
    }
    let p = (pos - response.rect.min) / response.rect.size();
    let rgb = sample(frame, [p.x, p.y]);
    let brush = ui.painter().with_clip_rect(response.rect);
    brush.circle_filled(pos, 9., Color32::WHITE);
    brush.circle_filled(pos, 7.5, Color32::BLACK);
    brush.circle_filled(pos, 6.5, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
    response.clicked().then_some(rgb)
}

fn from_photo(ui: &mut Ui, list: &[Photo], current: usize) -> Option<[u8; 3]> {
    let key = Id::new("fabric-source-photo");
    let cached = ui.ctx().data(|d| d.get_temp::<Id>(key));
    let mut index = list
        .iter()
        .position(|p| Some(Id::new(p.id.0)) == cached)
        .unwrap_or(current.min(list.len() - 1));
    ui.horizontal_wrapped(|ui| {
        ui.label("已导入原片");
        if ui
            .add_enabled(index > 0, egui::Button::new("上一张"))
            .clicked()
        {
            index -= 1;
        }
        let mut value = index + 1;
        if ui
            .add(
                egui::DragValue::new(&mut value)
                    .range(1..=list.len())
                    .speed(0.1),
            )
            .changed()
        {
            index = value - 1;
        }
        if ui
            .add_enabled(index + 1 < list.len(), egui::Button::new("下一张"))
            .clicked()
        {
            index += 1;
        }
    });
    let photo = &list[index];
    ui.ctx()
        .data_mut(|d| d.insert_temp(key, Id::new(photo.id.0)));
    let cache = Id::new("fabric-reference");
    let tag = Id::new((photo.id.0, photo.source_rev));
    let existing = ui.ctx().data(|d| d.get_temp::<Preview>(cache));
    let preview = existing.filter(|old| old.tag == tag).unwrap_or_else(|| {
        let base = photo.base.fit_within(640);
        let frame = ColorImage::from_rgb([base.w, base.h], &base.to_u8());
        let texture = ui.ctx().load_texture(
            "fabric-reference",
            frame.clone(),
            egui::TextureOptions::LINEAR,
        );
        let next = Preview {
            tag,
            texture,
            frame: Arc::new(frame),
        };
        ui.ctx().data_mut(|d| d.insert_temp(cache, next.clone()));
        next
    });
    draw(ui, &preview.frame, &preview.texture)
}

pub(crate) fn controls(ui: &mut Ui, setting: &mut Fabric, source: Source<'_>) {
    let key = Id::new("fabric-last-swatch");
    let last = ui.ctx().data(|d| d.get_temp::<[u8; 3]>(key));
    ui.horizontal_wrapped(|ui| {
        let [r, g, b] = setting.rgb;
        ui.monospace(format!("#{r:02X}{g:02X}{b:02X}"));
        if let Some(rgb) = last.filter(|&v| v != setting.rgb) {
            if ui.small_button("沿用上次取色").clicked() {
                setting.rgb = rgb;
            }
        }
        if last.is_some() && ui.small_button("忘记色样").clicked() {
            ui.ctx().data_mut(|d| {
                d.remove::<[u8; 3]>(key);
                d.remove::<Id>(Id::new("fabric-source-photo"));
                d.remove::<Preview>(Id::new("fabric-reference"));
            });
        }
    });
    let label = match &source {
        Source::Photos(p, _) if !p.is_empty() => "从已导入的原片取色",
        Source::Outfit(Some(_)) => "从本次服装参考图取色",
        _ => return,
    };
    let _section = egui::CollapsingHeader::new(label).show(ui, |ui| {
        ui.small("点衣料中间色，避开阴影和反光。色样仅在本次打开期间共享。");
        let picked = match source {
            Source::Photos(list, current) => from_photo(ui, list, current),
            Source::Outfit(Some((image, handle))) => {
                let texture = handle.get_or_insert_with(|| {
                    ui.ctx().load_texture(
                        "reference-cloth",
                        image.clone(),
                        egui::TextureOptions::LINEAR,
                    )
                });
                draw(ui, image, texture)
            }
            _ => None,
        };
        if let Some(rgb) = picked {
            setting.rgb = rgb;
            ui.ctx().data_mut(|d| d.insert_temp(key, rgb));
            ui.ctx().request_repaint();
        }
    });
    #[cfg(test)]
    ui.ctx()
        .data_mut(|d| d.insert_temp(Id::new("cloth-header-rect"), _section.header_response.rect));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_click_only_copies_colour_in_the_current_window() {
        let ctx = egui::Context::default();
        ctx.style_mut(|s| s.animation_time = 0.);
        let original = ColorImage::from_rgb([50, 50], &[81, 36, 134].repeat(2500));
        let mut setting = Fabric {
            rgb: [78, 90, 100],
            amount: 69,
        };
        let mut time = 0.;
        let mut texture = None;
        let mut draw = |events| {
            time += 0.15;
            let raw = egui::RawInput {
                time: Some(time),
                events,
                ..Default::default()
            };
            let _ = ctx.run(raw, |cx| {
                egui::CentralPanel::default().show(cx, |ui| {
                    controls(
                        ui,
                        &mut setting,
                        Source::Outfit(Some((&original, &mut texture))),
                    );
                });
            });
        };
        draw(vec![]);
        for key in ["cloth-header-rect", "cloth-reference-rect"] {
            draw(vec![]);
            let pos = ctx
                .data(|d| d.get_temp::<egui::Rect>(Id::new(key)))
                .expect(key)
                .center();
            for pressed in [true, false] {
                draw(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::default(),
                    },
                ]);
            }
        }
        let key = Id::new("fabric-last-swatch");
        assert_eq!(
            setting,
            Fabric {
                rgb: [81, 36, 134],
                amount: 69
            }
        );
        assert_eq!(ctx.data(|d| d.get_temp::<[u8; 3]>(key)), Some(setting.rgb));
        assert_eq!(
            egui::Context::default().data(|d| d.get_temp::<[u8; 3]>(key)),
            None
        );
    }

    #[test]
    fn swatch_rejects_specular_thread_and_clamps_to_the_photo() {
        let mut data = vec![90u8; 27];
        data[12..15].fill(254);
        let frame = ColorImage::from_rgb([3, 3], &data);
        for p in [[0.5, 0.5], [1., 1.], [-0.2, 1.1]] {
            assert_eq!(sample(&frame, p), [90; 3]);
        }
        let red = ColorImage::from_rgb([1, 1], &[201, 9, 28]);
        assert_eq!(sample(&red, [0., 0.]), [201, 9, 28]);
    }
}
