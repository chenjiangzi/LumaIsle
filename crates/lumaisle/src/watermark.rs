//! Export-only watermark controls. The proof uses the current edited preview
//! and the same placement function as the full-resolution encoder.
use eframe::egui::{self, Color32, Pos2, Rect, Sense, TextureHandle, Ui, Vec2};
use lumacore::watermark::Watermark;

use crate::theme;

#[derive(Default)]
pub(crate) struct Editor {
    pub enabled: bool,
    mark: Watermark,
    preview: Option<Result<TextureHandle, String>>,
}

impl Editor {
    pub fn from_project(mark: Option<Watermark>) -> Self {
        Self { enabled: mark.is_some(), mark: mark.unwrap_or_default(), preview: None }
    }

    pub fn snapshot(&self) -> Option<Watermark> {
        self.enabled.then(|| self.mark.clone())
    }

    pub fn show(&mut self, ui: &mut Ui, photo: Option<&TextureHandle>) {
        ui.checkbox(&mut self.enabled, "导出水印");
        if !self.enabled {
            return;
        }
        let mut cfg = self.mark.config().clone();
        let mut reload = false;
        ui.horizontal(|ui| {
            if ui.selectable_label(cfg.logo.is_none(), "文字").clicked() {
                cfg.logo = None;
            }
            if ui.selectable_label(cfg.logo.is_some(), "选择 PNG…").clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("透明 PNG", &["png"]).pick_file() {
                    cfg.logo = Some(path);
                    reload = true;
                }
            }
            if cfg.logo.is_some() && ui.small_button("重新载入").clicked() {
                reload = true;
            }
        });
        if let Some(path) = &cfg.logo {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            ui.add(egui::Label::new(name).truncate()).on_hover_text(path.display().to_string());
        } else {
            ui.horizontal(|ui| {
                ui.color_edit_button_srgb(&mut cfg.color);
                ui.add(egui::TextEdit::singleline(&mut cfg.text)
                    .char_limit(80).hint_text("输入署名或版权信息").desired_width(ui.available_width()));
            });
        }
        for (label, value, range) in [
            ("宽度", &mut cfg.width, 3..=75),
            ("不透明度", &mut cfg.opacity, 1..=100),
            ("边距", &mut cfg.margin, 0..=20),
        ] {
            ui.horizontal(|ui| {
                ui.add_sized([64.0, theme::CONTROL_H], egui::Label::new(label).halign(egui::Align::Min));
                ui.spacing_mut().slider_width = (ui.available_width() - 54.0).max(80.0);
                ui.add(egui::Slider::new(value, range).suffix("%"));
            });
        }
        ui.horizontal(|ui| {
            let width = (ui.available_width() - theme::GAP * 2.0) * 0.5;
            ui.spacing_mut().item_spacing.x = theme::GAP * 2.0;
            position_grid(ui, "横幅及方图", &mut cfg.landscape, width);
            position_grid(ui, "竖幅", &mut cfg.portrait, width);
        });
        if self.mark.update(cfg, reload) {
            self.preview = None;
        }
        let preview = self.preview.get_or_insert_with(|| {
            let pixels = self.mark.preview()?;
            let size = [pixels.width() as usize, pixels.height() as usize];
            let stamp = egui::ColorImage::from_rgba_premultiplied(size, pixels.as_raw());
            Ok(ui.ctx().load_texture("watermark-preview", stamp, egui::TextureOptions::LINEAR))
        });
        let pal = theme::current(ui.ctx());
        match preview {
            Err(message) => { ui.colored_label(pal.status_err, message.as_str()); }
            Ok(stamp) => {
                let [w, h] = photo.map(TextureHandle::size).unwrap_or([1200, 800]);
                let Ok([x, y, dw, dh]) = self.mark.bounds(w as u32, h as u32) else { return };
                let scale = (ui.available_width() / w as f32).min(144.0 / h as f32);
                let (area, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h as f32 * scale), Sense::hover());
                let canvas = Rect::from_center_size(area.center(), Vec2::new(w as f32, h as f32) * scale);
                let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                if let Some(photo) = photo {
                    ui.painter().image(photo.id(), canvas, uv, Color32::WHITE);
                } else {
                    ui.painter().rect_filled(canvas, theme::RADIUS, Color32::from_gray(100));
                }
                let bounds = Rect::from_min_size(
                    canvas.min + Vec2::new(x as f32, y as f32) * scale,
                    Vec2::new(dw as f32, dh as f32) * scale,
                );
                let opacity = self.mark.config().opacity.min(100) as f32 / 100.0;
                ui.painter().image(stamp.id(), bounds, uv, Color32::WHITE.linear_multiply(opacity));
                ui.weak("仅在导出时添加，随工程保存设置");
            }
        }
    }
}

fn position_grid(ui: &mut Ui, label: &str, active: &mut u8, width: f32) {
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.small(label);
        ui.spacing_mut().item_spacing = Vec2::splat(3.0);
        ui.spacing_mut().interact_size = Vec2::splat(18.0);
        let pal = theme::current(ui.ctx());
        let names = ["左上", "上中", "右上", "左中", "居中", "右中", "左下", "下中", "右下"];
        for row in 0..3 {
            ui.horizontal(|ui| {
                for col in 0..3 {
                    let pos = row * 3 + col;
                    let (rect, hit) = ui.allocate_exact_size(Vec2::new((width - 6.0) / 3.0, 20.0), Sense::click());
                    if hit.clone().on_hover_text(names[pos as usize]).clicked() {
                        *active = pos;
                    }
                    let selected = pos == *active;
                    let fill = if selected { pal.accent } else if hit.hovered() { pal.accent_glass } else { pal.glass_well_bg };
                    ui.painter().rect_filled(rect, theme::INNER_RADIUS, fill);
                    ui.painter().circle_filled(rect.center(), 2.0, if selected { Color32::WHITE } else { pal.text_muted });
                }
            });
        }
    });
}
