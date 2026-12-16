use eframe::egui::{self, Color32, Painter, PointerButton, Pos2, Rect, Response, Vec2};
use lumacore::repair::{Mode, Stroke};

use crate::{gui::{App, RailTab}, theme, widgets};

pub(crate) struct RepairTool {
    pub active: bool,
    mode: Mode,
    radius: f32,
    opacity: f32,
    feather: f32,
    source: Option<Pos2>,
    pending: Vec<Pos2>,
}

impl RepairTool {
    pub(crate) fn enable_tone(&mut self, mode: Mode) {
        if !self.mode.tonal() {
            self.opacity = 0.22;
            self.feather = 0.78;
            self.radius = 0.04;
        }
        self.mode = mode;
        self.active = true;
        self.reset_sample();
    }
    pub(crate) fn enable_inpaint(&mut self) {
        self.mode = Mode::Inpaint;
        self.active = true;
        self.opacity = 1.;
        self.feather = 0.12;
        self.reset_sample();
    }

    pub(crate) fn enable_pedestrian(&mut self) {
        self.enable_inpaint();
        self.mode=Mode::Pedestrian;
    }
    pub fn new(active: bool) -> Self {
        Self {
            active, mode: Mode::Heal, radius: 0.02, opacity: 1.0, feather: 0.45,
            source: None, pending: Vec::new(),
        }
    }

    pub fn reset_sample(&mut self) {
        self.source = None;
        self.pending.clear();
    }

    pub fn stop(&mut self) {
        self.active = false;
        self.reset_sample();
    }

    fn add_point(&mut self, point: Pos2, size: Vec2) {
        if let Some(&start) = self.pending.last() {
            let delta = point - start;
            let spacing = self.radius * size.max_elem() * 0.42;
            let steps = ((delta * size).length() / spacing.max(0.25)).floor() as usize;
            for i in 1..=steps.min(2048usize.saturating_sub(self.pending.len())) {
                self.pending.push(start + delta * (i as f32 / steps as f32));
            }
        } else {
            self.pending.push(point);
        }
    }

    fn finish(&mut self) -> Option<Stroke> {
        let first = self.pending.first().copied()?;
        let offset = self.source.map_or(Vec2::ZERO, |s| s - first);
        let points = self.pending.drain(..).map(|p| [p.x, p.y]).collect();
        if matches!(self.mode, Mode::Patch | Mode::Clone) && self.source.is_none() {
            return None;
        }
        Some(Stroke {
            mode: self.mode, radius: self.radius, opacity: self.opacity,
            feather: self.feather, offset: [offset.x, offset.y], points,
        })
    }
}

impl App {
    pub(crate) fn activate_repair(&mut self) {
        self.repair.active = true;
        self.brush_mode = false;
        self.split_ab = false;
        self.crop_overlay = false;
        self.anchor_mode = false;
        self.face_select_mode = false;
        self.show_original = false;
    }

    pub(crate) fn repair_shortcuts(&mut self, ctx: &egui::Context, smaller: bool, bigger: bool) {
        if self.photo().is_none() { return; }
        let next = ctx.input(|i| {
            if i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt {
                None
            } else if i.key_pressed(egui::Key::J) {
                Some(if i.modifiers.shift { Mode::Patch } else { Mode::Heal })
            } else if i.key_pressed(egui::Key::S) {
                Some(Mode::Clone)
            } else { None }
        });
        if let Some(mode) = next {
            self.set_rail_tab(RailTab::Repair);
            self.activate_repair();
            self.repair.reset_sample();
            if self.repair.mode.tonal() { self.repair.opacity=1.; self.repair.feather=0.45; }
            self.repair.mode = mode;
        }
        if self.repair.active && (smaller || bigger) {
            let factor = if smaller { 1.0 / 1.2 } else { 1.2 };
            self.repair.radius = (self.repair.radius * factor).clamp(0.002, 0.12);
        }
    }

    pub(crate) fn repair_panel(&mut self, ui: &mut egui::Ui) {
        let Some(photo) = self.photo() else {
            ui.weak("导入照片后，可修复污点或从画面取样。");
            return;
        };
        let count = photo.liquify.repairs.len();
        let edge = photo.source_dims.0.max(photo.source_dims.1) as f32;
        let pal = theme::current(ui.ctx());
        let mut tab = usize::from(self.repair.mode.tonal());
        ui.horizontal_wrapped(|ui|{
            use crate::subscription::Portrait;
            if ui.button("Gemini 去路人").clicked(){self.portrait_edit(Portrait::Passer,None);}
            if ui.button("面部去遮挡").clicked(){self.portrait_edit(Portrait::Occlusion,None);}
        });
        if widgets::segmented_tabs(ui, &["修复与消除","光影与色彩"], &mut tab) {
            if tab == 1 { self.repair.enable_tone(Mode::Dodge); }
            else { self.repair = RepairTool::new(true); }
            self.activate_repair();
        }
        ui.add_space(theme::GAP);
        if tab == 0 {
            let modes = [Mode::Heal, Mode::Patch, Mode::Clone, Mode::Inpaint];
            let mut selected = modes.iter().position(|&m| m == self.repair.mode).unwrap_or(3);
            if widgets::segmented_tabs(ui, &["污点修复", "取样修补", "仿制图章", "智能消除"], &mut selected) {
                if modes[selected] == Mode::Inpaint {
                    self.repair.enable_inpaint();
                } else {
                    self.repair.mode = modes[selected];
                    self.repair.reset_sample();
                }
                self.activate_repair();
            }
            if matches!(self.repair.mode,Mode::Inpaint|Mode::Pedestrian) {
                let mut person=self.repair.mode==Mode::Pedestrian;
                if ui.checkbox(&mut person,"点选路人 · 自动找轮廓").changed() {
                    self.repair.enable_inpaint();
                    if person { self.repair.mode=Mode::Pedestrian; }
                }
            }
        } else {
            let (mut kind,mut range) = match self.repair.mode {
                Mode::BurnShadows => (1,0), Mode::Burn => (1,1), Mode::BurnHighlights => (1,2),
                Mode::DodgeShadows => (0,0), Mode::DodgeHighlights => (0,2),
                Mode::Saturate => (2,1), Mode::Desaturate => (3,1), _ => (0,1),
            };
            let mut changed=widgets::segmented_tabs(ui, &["减淡","加深","加饱和","减饱和"], &mut kind);
            if kind<2 {
                widgets::sub_label(ui,"作用范围",None);
                changed |= widgets::segmented_tabs(ui, &["阴影","中间调","高光"], &mut range);
            }
            if changed {
                self.repair.enable_tone(match kind {
                    0 => [Mode::DodgeShadows,Mode::Dodge,Mode::DodgeHighlights][range],
                    1 => [Mode::BurnShadows,Mode::Burn,Mode::BurnHighlights][range],
                    2 => Mode::Saturate, _ => Mode::Desaturate,
                });
                self.activate_repair();
            }
        }
        ui.add_space(theme::GAP);
        let hint = match self.repair.mode {
            Mode::Heal => "单击污点或拖动涂抹，从周围寻找相近纹理。",
            Mode::Patch => "先点取样区，再涂抹目标。修补时匹配目标周围的颜色。",
            Mode::Clone => "先点取样区，再涂抹目标。图章保留取样区的颜色和纹理。",
            Mode::Inpaint => "涂满要消除的物体并略盖住边缘，松开后在本机补全。连续的消除笔触会合并计算。",
            Mode::Pedestrian => "单击独立人物的身体内部。识别出多张相连人脸时会停止，请撤销此笔后改用画笔。",
            Mode::Saturate | Mode::Desaturate => "涂抹改变局部色彩浓度，尽量保留原有亮度。",
            _ => "在画面上涂抹，按明暗范围调整。重复落笔可叠加强度。",
        };
        ui.label(egui::RichText::new(hint).size(12.0).color(pal.text_secondary));
        if matches!(self.repair.mode,Mode::Inpaint|Mode::Pedestrian) && lumacore::repair::inpaint_model().is_none() {
            self.repair.stop();
            ui.colored_label(pal.status_err, "缺少 models/lama_fp32.onnx，智能消除不可用");
            return;
        }
        if matches!(self.repair.mode, Mode::Patch | Mode::Clone) {
            ui.horizontal(|ui| {
                ui.label(if self.repair.source.is_some() { "已取样" } else { "等待取样" });
                if ui.button("重新取样").on_hover_text("也可按住 Alt 单击").clicked() {
                    self.repair.reset_sample();
                    self.activate_repair();
                }
            });
        }
        ui.add_space(6.0);
        ui.separator();
        let width = ui.available_width();
        if self.repair.mode != Mode::Pedestrian {
        ui.spacing_mut().slider_width = (width - 72.0).max(80.0);
        for (label, value, min, max) in [
            ("半径", &mut self.repair.radius, 0.2, 12.0),
            ("羽化", &mut self.repair.feather, 0.0, 100.0),
            ("不透明度", &mut self.repair.opacity, 1.0, 100.0),
        ] {
            let mut pct = *value * 100.0;
            ui.label(label);
            if ui.add(egui::Slider::new(&mut pct, min..=max).suffix("%").max_decimals(1)).changed() {
                *value = pct / 100.0;
            }
        }
        ui.weak(format!("半径约 {:.0} 原图像素  ·  [ 和 ] 调整大小", edge * self.repair.radius));
        }
        ui.add_space(8.0);
        let active = self.repair.active;
        let button = egui::Button::new(if active { "完成修复" } else { "启用画笔" });
        if ui.add_sized([width, theme::CONTROL_H], button).clicked() {
            if active { self.repair.stop(); } else { self.activate_repair(); }
        }
        ui.add_space(6.0);
        ui.separator();
        ui.label(format!("本张照片  ·  {count} 笔"));
        ui.add_enabled_ui(count > 0, |ui| {
            ui.horizontal(|ui| {
                let size = [(width - theme::GAP) * 0.5, theme::CONTROL_H];
                if ui.add_sized(size, egui::Button::new("撤销一笔")).clicked() {
                    self.edit_current("移除最后一笔修复", false, |p| { p.liquify.repairs.pop(); });
                }
                if ui.add_sized(size, egui::Button::new("清空修复")).clicked() {
                    self.edit_current("清空修复", false, |p| p.liquify.repairs.clear());
                }
            });
        });
        ui.weak("J 修复   Shift+J 修补   S 图章   Esc 退出");
    }

    pub(crate) fn repair_canvas(&mut self, response: &Response, painter: &Painter, target: Rect, original: bool) {
        if original || !target.is_positive() {
            self.repair.pending.clear();
            return;
        }
        let norm = |p: Pos2| ((p - target.min) / target.size()).to_pos2();
        let pixel = |p: Pos2| target.min + p.to_vec2() * target.size();
        let radius = self.repair.radius * target.size().max_elem();
        let btn = PointerButton::Primary;
        let current = response.interact_pointer_pos().filter(|p| target.contains(*p));
        let tool = &mut self.repair;
        let sample = matches!(tool.mode, Mode::Patch | Mode::Clone) &&
            (tool.source.is_none() || response.ctx.input(|i| i.modifiers.alt));
        if tool.mode==Mode::Pedestrian {
            if current.is_some(){response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);}
            if response.clicked_by(btn) {
                if let Some(p)=current {
                    let p=norm(p);
                    let stroke=Stroke{mode:Mode::Pedestrian,radius:0.02,opacity:1.,feather:0.1,offset:[0.;2],points:vec![[p.x,p.y]]};
                    self.edit_current("点选路人",false,|photo|photo.liquify.repairs.push(stroke));
                }
            }
            return;
        }
        if let Some(p) = current {
            if sample && response.clicked_by(btn) {
                tool.source = Some(norm(p));
                tool.pending.clear();
                self.status = "已取样，涂抹目标位置即可修复".into();
            } else if !sample && (response.clicked_by(btn) || response.dragged_by(btn)) {
                if response.drag_started_by(btn) {
                    if let Some(origin) = response.ctx.input(|i| i.pointer.press_origin()).filter(|p| target.contains(*p)) {
                        tool.add_point(norm(origin), target.size());
                    }
                }
                tool.add_point(norm(p), target.size());
            }
        }
        let painter = painter.with_clip_rect(target.intersect(painter.clip_rect()));
        if let Some(p) = response.hover_pos().filter(|p| target.contains(*p)) {
            response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            painter.circle_stroke(p, radius, (2.5, Color32::BLACK));
            painter.circle_stroke(p, radius, (1.2, Color32::WHITE));
        }
        if let Some(source) = tool.source {
            let p = pixel(source);
            let color = Color32::from_rgb(90, 215, 255);
            painter.circle_stroke(p, radius, (1.5, color));
            painter.line_segment([p - Vec2::X * 5., p + Vec2::X * 5.], (1.5, color));
            painter.line_segment([p - Vec2::Y * 5., p + Vec2::Y * 5.], (1.5, color));
        }
        for &p in &tool.pending {
            painter.circle_filled(pixel(p), radius, Color32::from_rgba_unmultiplied(64, 169, 255, 40));
        }
        if response.drag_stopped_by(btn) || response.clicked_by(btn) {
            if let Some(stroke) = tool.finish() {
                let label = if stroke.mode == Mode::Inpaint { "智能消除" } else if stroke.mode.tonal() { "光影与色彩画笔" } else { "手动修复" };
                self.edit_current(label, false, |photo| photo.liquify.repairs.push(stroke));
            }
        } else if !response.ctx.input(|i| i.pointer.primary_down()) {
            tool.pending.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inpainting_uses_the_whole_drag_without_requesting_a_sample() {
        let mut brush = RepairTool::new(true);
        brush.mode = Mode::Inpaint;
        brush.add_point(Pos2::new(0.4, 0.3), Vec2::splat(800.0));
        brush.add_point(Pos2::new(0.6, 0.3), Vec2::splat(800.0));
        let stroke = brush.finish().unwrap();
        assert!(stroke.points.len() > 10);
        assert_eq!(stroke.offset, [0.; 2]);
        assert_eq!(stroke.mode, Mode::Inpaint);
    }
    #[test]
    fn interpolates_one_undoable_stroke_and_forgets_source_on_switch() {
        let mut brush = RepairTool::new(true);
        brush.mode = Mode::Clone;
        brush.source = Some(Pos2::new(0.2, 0.3));
        brush.add_point(Pos2::new(0.4, 0.3), Vec2::splat(800.0));
        brush.add_point(Pos2::new(0.6, 0.3), Vec2::splat(800.0));
        let stroke = brush.finish().unwrap();
        assert!(stroke.points.len() > 10);
        assert_eq!(stroke.offset, [-0.2, 0.0]);
        assert!(brush.pending.is_empty());
        brush.stop();
        assert!(brush.source.is_none() && !brush.active);
    }
}
