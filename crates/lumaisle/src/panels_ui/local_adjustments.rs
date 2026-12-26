//! Layer controls and temporary canvas handles. Only the layers belong to the photo's recipe.

use eframe::egui::{self, Color32, Rect, Stroke, Vec2};
use lumacore::local::{Action, BrushStroke, LocalLayer, Shape};

use crate::{
    gui::{App, RailTab},
    theme,
    widgets::{self, TrackStyle},
};

pub(crate) fn layer_name(layer: &LocalLayer) -> &'static str {
    match layer.shape {
        Shape::Full => "全图",
        Shape::Brush => "画笔蒙版",
        Shape::Radial => "径向光区",
        Shape::Linear => "线性渐变",
        Shape::Person if layer.invert => "背景",
        Shape::Person => "人物",
        Shape::Matte if layer.invert => "精细背景",
        Shape::Matte => "精细人像",
        Shape::DepthRange => "深度范围",
        Shape::ColorRange if layer.advanced.point=>"点颜色",
        Shape::ColorRange => "颜色范围",
        Shape::LuminanceRange => "亮度范围",
        Shape::MagicWand => "魔棒选区",
        Shape::Rectangle => "矩形选区",
        Shape::Ellipse => "椭圆选区",
        Shape::Lasso => "套索选区",
        Shape::FaceSkin => "面部皮肤",
        Shape::BodySkin => "身体皮肤",
        Shape::Hair => "头发",
        Shape::Clothes => "衣服",
        Shape::Brows => "眉毛",
        Shape::Eyes => "眼睛",
        Shape::Iris => "虹膜",
        Shape::Lips => "嘴唇",
        Shape::Sky => "天空",
        Shape::Grass => "草地",
        Shape::Ground => "地面",
        Shape::Building => "建筑",
        Shape::Water => "水面",
        Shape::Sand => "沙地",
        Shape::Mountain => "山体",
        Shape::Rock => "岩石",
        Shape::Trees => "树木",
        Shape::Flowers => "花卉",
        Shape::Vehicles => "车辆",
        Shape::Pets => "猫狗",
        Shape::Pedestrian => "点选路人",
    }
}

fn canvas_id() -> egui::Id {
    egui::Id::new("local-mask-position")
}

fn correcting(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(canvas_id().with("correct"))).unwrap_or(false)
}

impl App {
    pub(super) fn add_clothing_selection(&mut self, ctx: &egui::Context) {
        let Some(photo) = self.photo() else { return };
        if lumacore::local::segmentation_model().is_none() {
            self.status = "缺少衣服分区模型 selfie_multiclass.onnx".into();
            return;
        }
        let selection = egui::Id::new(("local-selection", photo.id.0));
        let index = photo.params.local_layers.len();
        self.clear_local_canvas(ctx);
        self.edit_current("衣服改色", false, |p| p.params.local_layers.push(
            LocalLayer { shape: Shape::Clothes, ..Default::default() }));
        ctx.data_mut(|d| d.insert_temp(selection, index));
        self.set_rail_tab(RailTab::Color);
        self.focus_group = Some(lumacore::groups::LOCAL_ADJUSTMENTS);
        self.focus_frames = 6;
    }

    pub(crate) fn clear_local_canvas(&self, ctx: &egui::Context) {
        ctx.data_mut(|d| d.remove::<(u64, usize)>(canvas_id()));
        ctx.data_mut(|d| d.remove::<bool>(canvas_id().with("correct")));
        ctx.data_mut(|d| d.remove::<Vec<[f32; 2]>>(canvas_id().with("stroke")));
    }

    fn activate_local_canvas(&mut self, ctx: &egui::Context, photo_id: u64, index: usize) {
        self.clear_local_canvas(ctx);
        self.brush_mode = false;
        self.anchor_mode = false;
        self.face_select_mode = false;
        self.split_ab = false;
        self.crop_overlay = false;
        self.show_original = false;
        let photo = &mut self.photos[self.current];
        if (photo.params.local_layers[index].shape.is_range() || photo.params.local_layers[index].shape==Shape::DepthRange)
            && photo.rendered_spec.is_some_and(|spec| self.preview.range_input(spec).is_none())
            && !self.preview.is_busy()
        {
            // Returning to a photo can reuse its GPU texture with no matching CPU cache.
            photo.rendered_spec = None;
            photo.submitted_spec = None;
        }
        ctx.data_mut(|d| d.insert_temp(canvas_id(), (photo_id, index)));
    }

    pub(crate) fn local_canvas_index(&self, ctx: &egui::Context) -> Option<usize> {
        if self.rail_tab != RailTab::Color || self.brush_mode || self.anchor_mode
            || self.face_select_mode || self.split_ab || self.crop_overlay
        {
            self.clear_local_canvas(ctx);
            return None;
        }
        let (id, index) = ctx.data(|d| d.get_temp::<(u64, usize)>(canvas_id()))?;
        let photo = self.photo()?;
        let layer = photo.params.local_layers.get(index)?;
        (id == photo.id.0 && (!layer.shape.is_automatic() || layer.shape==Shape::DepthRange || correcting(ctx))).then_some(index)
    }

    pub(super) fn local_adjustments(&mut self, ui: &mut egui::Ui, query: &str) {
        if !query.is_empty() && !["局部调色", "蒙版", "径向光区", "线性渐变", "人物", "背景", "补光",
            "全图", "局部碎发", "碎发", "细线", "肩袖", "手指", "衣色", "只换衣色", "选区点修", "选区消除", "换景", "换天空", "换背景", "局部改色", "色相", "不透明度", "透明抠图", "导出蒙版",
            "场景特效", "夕阳", "镜头光晕", "薄雾", "雨丝", "飘雪", "精细抠图", "精细人像", "精细背景", "发丝", "创成式填充", "扩图","订阅","chatgpt","gemini",
            "画笔蒙版", "擦除", "羽化", "曝光", "色温", "饱和度", "对比度", "高光", "阴影", "色调",
            "点颜色","蒙版组合","局部曲线","局部颜色分级","深度范围","颜色范围", "亮度范围", "魔棒选区", "矩形选区", "椭圆选区", "套索选区", "边缘调整", "扩张", "收缩", "平滑",
            "取样", "人像分区", "面部皮肤", "身体皮肤", "头发", "衣服",
            "场景分区", "天空", "草地", "地面", "建筑物", "水面", "沙地", "山体", "岩石",
            "树木", "花卉", "车辆", "动物", "宠物", "猫狗",
            "眉毛", "眼睛", "虹膜", "嘴唇", "local_layers"].iter().any(|s| s.contains(query))
        {
            self.clear_local_canvas(ui.ctx());
            return;
        }
        let count = self.photo().map_or(0, |p| p.params.local_layers.len());
        let focus = self.focus_group == Some(lumacore::groups::LOCAL_ADJUSTMENTS) && self.focus_frames > 0;
        if focus {
            let open = ui.make_persistent_id(("section_open", "sec_local"));
            ui.ctx().data_mut(|d| d.insert_temp(open, true));
        }
        let (body, reset, header) = widgets::section_header_with_reset(
            ui, "sec_local", "局部调色", None, count, count != 0, focus || !query.is_empty(),
            |ui| self.local_controls(ui),
        );
        if body.is_none() || reset {
            self.clear_local_canvas(ui.ctx());
        }
        if reset {
            self.edit_current("清空局部调色", false, |p| p.params.local_layers.clear());
        }
        if focus && self.focus_group.is_some() {
            header.scroll_to_me(Some(egui::Align::TOP));
        }
    }

    #[cfg(test)]
    pub(crate) fn draw_local_controls_for_test(&mut self, ui: &mut egui::Ui) {
        self.local_controls(ui);
    }

    fn local_controls(&mut self, ui: &mut egui::Ui) {
        let Some(photo) = self.photo() else {
            ui.weak("导入图片后可调节");
            return;
        };
        let photo_id = photo.id.0;
        let selection = egui::Id::new(("local-selection", photo_id));
        let count = photo.params.local_layers.len();
        let mut index = ui.ctx().data(|d| d.get_temp::<usize>(selection))
            .unwrap_or(0).min(count.saturating_sub(1));
        let model = crate::runtime::ModelRegistry::global().bg_model.is_some();
        static PART_MODELS: std::sync::OnceLock<(bool, bool, bool, bool)> = std::sync::OnceLock::new();
        let &(has_parts, has_mesh, has_scene, has_pets) = PART_MODELS.get_or_init(|| (
            lumacore::local::segmentation_model().is_some(),
            crate::runtime::ModelRegistry::global().facemesh_model.is_some() && lumacore::face::default_model().is_some(),
            lumacore::local::scene_model().is_some(),
            lumacore::local::pet_model().is_some(),
        ));
        let families=["常用选区","人像分区","场景分区"];
        let family_id=selection.with("mask-family");
        let query=self.panel_query.trim();
        let mut family=ui.ctx().data(|d|d.get_temp::<usize>(family_id)).unwrap_or(0);
        let rows=[
            &[("精细人像",Shape::Matte,false), ("精细背景",Shape::Matte,true),("深度范围",Shape::DepthRange,false),("点颜色",Shape::ColorRange,false)][..],
            &[
                ("径向", Shape::Radial, false), ("渐变", Shape::Linear, false),
                ("人物", Shape::Person, false), ("背景", Shape::Person, true),
            ][..],
            &[
                ("画笔", Shape::Brush, false), ("魔棒", Shape::MagicWand, false),
                ("颜色范围", Shape::ColorRange, false), ("亮度范围", Shape::LuminanceRange, false),
            ][..],
            &[
                ("矩形",Shape::Rectangle,false), ("椭圆",Shape::Ellipse,false), ("套索",Shape::Lasso,false),
                ("全图",Shape::Full,false),
            ][..],
            &[
                ("面部皮肤", Shape::FaceSkin, false), ("身体皮肤", Shape::BodySkin, false),
                ("头发", Shape::Hair, false), ("衣服", Shape::Clothes, false),
            ][..],
            &[
                ("眉毛", Shape::Brows, false), ("眼睛", Shape::Eyes, false),
                ("虹膜", Shape::Iris, false), ("嘴唇", Shape::Lips, false),
            ][..],
            &[
                ("天空", Shape::Sky, false), ("草地", Shape::Grass, false),
                ("地面", Shape::Ground, false), ("建筑", Shape::Building, false),
            ][..],
            &[
                ("水面", Shape::Water, false), ("沙地", Shape::Sand, false),
                ("山体", Shape::Mountain, false), ("岩石", Shape::Rock, false),
            ][..],
            &[
                ("树木", Shape::Trees, false), ("花卉", Shape::Flowers, false),
                ("车辆", Shape::Vehicles, false), ("猫狗", Shape::Pets, false),
            ][..],
        ];
        let group = |shape:Shape| {
            if shape.uses_scene(){2}else if shape.uses_mesh() || shape.uses_segmentation(){1}else{0}
        };
        if !query.is_empty() {
            if let Some(i)=families.iter().position(|s|s.contains(query)) {family=i;}
            else if let Some(&(_,shape,_))=rows.iter().flat_map(|row|row.iter()).find(|(name,_,_)|name.contains(query)) {
                family=group(shape);
            }
        }
        if widgets::segmented_tabs(ui,&families,&mut family) {
            ui.ctx().data_mut(|d|d.insert_temp(family_id,family));
            self.panel_query.clear();
        }
        for row in rows {
            if group(row[0].1)!=family {continue;}
            let width = (ui.available_width() + theme::GAP) / row.len() as f32 - theme::GAP;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = theme::GAP;
                for &(name, shape, invert) in row {
                    let button = egui::Button::new(name).min_size(Vec2::new(width, theme::CONTROL_H));
                    let missing = if shape==Shape::DepthRange && lumacore::bg::depth_model().is_none(){ Some("缺少深度模型") } else if shape == Shape::Matte && lumacore::onnx::find_model("LUMA_MODNET",&["models/modnet.onnx"], &[]).is_none() {
                        Some("缺少精细抠图模型 modnet.onnx")
                    } else if shape == Shape::Pets && !has_pets {
                        Some("缺少猫狗分区模型 deeplab-pets.onnx")
                    } else if shape.uses_scene() && shape != Shape::Pets && !has_scene {
                        Some("缺少场景分区模型 pp-mobileseg-base.onnx")
                    } else if shape.uses_segmentation() && !has_parts {
                        Some("缺少人像分区模型 selfie_multiclass.onnx")
                    } else if shape.uses_mesh() && !has_mesh {
                        Some("缺少人脸检测或网格模型 yunet.onnx / facemesh.onnx")
                    } else if shape == Shape::Person && !model {
                        Some("缺少人物分割模型 bgclxc.onnx")
                    } else { None };
                    if ui.add_enabled(missing.is_none(), button)
                        .on_disabled_hover_text(missing.unwrap_or_default())
                        .clicked()
                    {
                        let mut layer = LocalLayer { shape, invert, exposure: if shape == Shape::Full {0.} else if invert { -20.0 } else { 20.0 }, ..Default::default() };
                        layer.advanced.point=name=="点颜色";
                        if shape == Shape::Brush { layer.radius = 6.0; }
                        if shape == Shape::MagicWand { layer.range = 10.0; }
                        self.edit_current("添加局部调色", false, |p| p.params.local_layers.push(layer));
                        index = count;
                        if shape.is_automatic() {
                            self.clear_local_canvas(ui.ctx());
                        } else {
                            self.activate_local_canvas(ui.ctx(), photo_id, index);
                        }
                    }
                }
            });
        }
        let layers = &self.photos[self.current].params.local_layers;
        if layers.is_empty() {
            ui.weak("选择区域后可调色、消除、换景、添加特效或导出透明抠图");
            return;
        }
        if self.mask_organizer(ui,selection,index) {return;}
        let layers=&self.photos[self.current].params.local_layers;
        let old_index = index;
        let mut remove = false;
        let mut next = layers[index].clone();
        let label=|p:&LocalLayer|if p.name.trim().is_empty(){layer_name(p).to_owned()}else{p.name.clone()};
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("local-layer")
                .width((ui.available_width() - 112.0).max(90.0))
                .selected_text(format!("{} · {}", index + 1, label(&next)))
                .show_ui(ui, |ui| {
                    for (i, layer) in layers.iter().enumerate() {
                        let suffix = if layer.style_lock{"（锁定）"}else if layer.folder_hidden{"（组隐藏）"}else if layer.enabled { "" } else { "（关）" };
                        ui.selectable_value(&mut index, i, format!("{} · {}{suffix}", i + 1, label(layer)));
                    }
                });
            if old_index != index { next = layers[index].clone(); }
            ui.checkbox(&mut next.enabled, "启用");
            remove = ui.button("删除").clicked();
        });
        if old_index != index || remove {
            self.clear_local_canvas(ui.ctx());
        }
        if remove {
            self.edit_current("删除局部调色", false, |p| { p.params.local_layers.remove(index); });
            ui.ctx().data_mut(|d| {
                d.remove::<bool>(selection.with(("erase",index)));
                d.remove::<bool>(selection.with(("mask-preview",index)));
            });
            return;
        }
        ui.ctx().data_mut(|d| d.insert_temp(selection, index));
        ui.checkbox(&mut next.style_lock,"锁定选区 · 保护智能调色")
            .on_hover_text("智能候选会保留这个区域的原有效果，修图助手不能改写该选区。手动编辑和全图滑杆仍有效。");
        self.mask_statistics(ui,index);
        let mut duplicate=false;
        ui.horizontal(|ui|{
            ui.add(egui::TextEdit::singleline(&mut next.name).char_limit(32).desired_width((ui.available_width()-76.).max(75.)).hint_text(layer_name(&self.photos[self.current].params.local_layers[index])));
            duplicate=ui.small_button("复制蒙版").clicked();
        });
        if duplicate{
            next.name=format!("{} 副本",label(&next));
            self.clear_local_canvas(ui.ctx());
            self.edit_current("复制蒙版",false,|p|p.params.local_layers.insert(index+1,next));
            ui.ctx().data_mut(|d|d.insert_temp(selection,index+1));
            return;
        }
        let mut mode = match next.action {
            Action::Grade => 0, Action::Remove => 1, Action::Replace => 2, Action::Strands => 4, _ => 3,
        };
        let choose_picture = || rfd::FileDialog::new().set_title("选择换景素材")
            .add_filter("图片", &["jpg","jpeg","png","webp","tif","tiff","bmp"]).pick_file();
        if widgets::segmented_tabs(ui, &["调色","消除","换景","特效","碎发"], &mut mode) {
            match mode {
                0 => next.action = Action::Grade,
                1 if lumacore::repair::inpaint_model().is_some() => next.action = Action::Remove,
                1 => self.status = "消除需要 models/lama_fp32.onnx".into(),
                2 => {
                    if next.backdrop.is_none() { next.backdrop = choose_picture(); }
                    if next.backdrop.is_some() { next.action = Action::Replace; }
                }
                4=>{
                    if next.shape==Shape::Full {self.status="请使用画笔或小选区标记碎发，避免处理全图。".into();}
                    else{next.action=Action::Strands;}
                },
                _ => next.action = Action::Sunset,
            }
        }
        match next.action {
            Action::Strands=>{
                ui.weak("在选区内修复深浅细线。建议仅涂划发丝附近，避开眉眼、耳饰与文字。用不透明度调节力度。");
            }
            Action::Remove => {
                ui.weak("消除选区会先合并再补全，需保留周边像素。");
            }
            Action::Replace => {
                ui.horizontal(|ui| {
                    if ui.button("更换素材…").clicked() {
                        if let Some(path) = choose_picture() { next.backdrop = Some(path); }
                    }
                    if ui.button("重新载入").clicked() {
                        let photo = &mut self.photos[self.current];
                        photo.source_rev += 1;
                        photo.mark_recipe_dirty();
                    }
                });
                if let Some(path) = &next.backdrop {
                    ui.add(egui::Label::new(path.file_name().unwrap_or_default().to_string_lossy()).truncate())
                        .on_hover_text(path.display().to_string());
                }
            }
            Action::Grade => {}
            _ => {
                let effects = [Action::Sunset, Action::Flare, Action::Mist, Action::Rain, Action::Snow];
                let mut current = effects.iter().position(|&k| k == next.action).unwrap_or(0);
                if widgets::segmented_tabs(ui, &["夕阳","光晕","薄雾","雨丝","飘雪"], &mut current) {
                    next.action = effects[current];
                }
            }
        }
        let preview_id=selection.with(("mask-preview",index));
        let mut overlay=ui.data(|d|d.get_temp::<bool>(preview_id)).unwrap_or(false);
        let mut held=false;
        let mut depth=false;
        ui.horizontal_wrapped(|ui|{
            held=ui.button("按住查看选区").is_pointer_button_down_on();
            if ui.checkbox(&mut overlay,"常显红色").changed(){ui.data_mut(|d|d.insert_temp(preview_id,overlay));}
        });
        if next.shape==Shape::DepthRange{
            ui.horizontal_wrapped(|ui|{
                depth=ui.button("按住查看深度图").on_hover_text("白色近，黑色远").is_pointer_button_down_on();
                let picking=self.local_canvas_index(ui.ctx())==Some(index)&&!correcting(ui.ctx());
                if ui.selectable_label(picking,if picking{"结束取样"}else{"画布取深度"}).clicked(){
                    if picking{self.clear_local_canvas(ui.ctx());}else{self.activate_local_canvas(ui.ctx(),photo_id,index);}
                }
            });
        }
        if held || depth || (overlay && self.local_canvas_index(ui.ctx())!=Some(index)) {
            let photo=&self.photos[self.current];
            let mut preview=photo.params.clone();
            preview.image_layers.clear();
            preview.local_layers.clear();
            let mut selected=next.clone();
            selected.enabled=true;
            selected.preview_mask=true;
            selected.preview_depth=depth;
            preview.local_layers.push(selected);
            let key=format!("show-local-mask-{photo_id}-{index}-{}-{depth}",photo.recipe_gen);
            let text=if depth{"深度图 · 白近黑远"}else if overlay{"选区 · 常显红色"}else{"当前选区 · 松开恢复"};
            self.note_hover_preview(key,text.into(),preview,photo.cube.clone());
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut next.invert, "反选");
            if next.shape==Shape::Pedestrian {
                ui.weak("只选中点选的独立人物");
            } else if next.shape.uses_mesh() || next.shape.uses_segmentation() || next.shape.uses_scene() {
                ui.weak("全图同类区域 · 可用画笔修正");
            }
            if !next.shape.is_automatic() {
                let positioning = self.local_canvas_index(ui.ctx()) == Some(index) && !correcting(ui.ctx());
                let brush = next.shape == Shape::Brush;
                let label = match (next.shape, positioning) {
                    (shape,true) if shape.is_outline() => "取消框选",
                    (shape,false) if shape.is_outline() => "重新框选",
                    (Shape::Brush, true) => "完成绘制", (Shape::Brush, false) => "画布绘制",
                    (shape, true) if shape.is_range() => "结束取样",
                    (shape, false) if shape.is_range() => "画布取样",
                    (_, true) => "完成定位", (_, false) => "画布定位",
                };
                if ui.selectable_label(positioning, label).clicked() {
                    if positioning {
                        self.clear_local_canvas(ui.ctx());
                    } else {
                        self.activate_local_canvas(ui.ctx(), photo_id, index);
                    }
                }
                if brush {
                    let key = selection.with(("erase", index));
                    let has_paint = !next.strokes.is_empty();
                    let mut erase = has_paint && ui.ctx().data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
                    if ui.add_enabled(has_paint, egui::Checkbox::new(&mut erase, "擦除")).changed() {
                        ui.ctx().data_mut(|d| d.insert_temp(key, erase));
                    }
                    if ui.add_enabled(has_paint, egui::Button::new("清空")).clicked() {
                        next.strokes.clear();
                    }
                    if next.strokes.is_empty() {
                        ui.ctx().data_mut(|d| d.remove::<bool>(key));
                    }
                } else if next.shape.is_range() {
                    if let Some(rgb) = &mut next.sample {
                        if next.shape == Shape::MagicWand {
                            ui.weak(format!("位置 {:.0}% / {:.0}%", next.x, next.y));
                        } else if next.shape == Shape::ColorRange {
                            ui.color_edit_button_srgb(rgb);
                        } else {
                            let [r, g, b] = rgb.map(|c| c as f32);
                            let mut value = ((0.2126*r + 0.7152*g + 0.0722*b) / 2.55).round();
                            if ui.add(egui::DragValue::new(&mut value).range(0.0..=100.0).suffix("%")).changed() {
                                *rgb = [(value * 2.55).round() as u8; 3];
                            }
                        }
                    } else {
                        ui.weak("单击画面");
                    }
                } else if next.shape.is_outline() {
                    if positioning {ui.weak("在画布上拖动");}
                } else if ui.button("居中").clicked() {
                    next.x = 50.0;
                    next.y = 50.0;
                }
            }
        });
        if next.shape != Shape::Brush && (!next.shape.is_range() || next.sample.is_some())
            && (!next.shape.is_outline() || !next.outline.is_empty()) {
            ui.horizontal(|ui| {
                let painting = self.local_canvas_index(ui.ctx()) == Some(index) && correcting(ui.ctx());
                let key = selection.with(("erase", index));
                let erase = ui.ctx().data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
                for (subtract, text) in [(false, "画笔添加"), (true, "画笔减去")] {
                    let active = painting && subtract == erase;
                    if ui.selectable_label(active, text).on_hover_text("再次点击退出绘制").clicked() {
                        if active {
                            self.clear_local_canvas(ui.ctx());
                        } else {
                            self.activate_local_canvas(ui.ctx(), photo_id, index);
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(canvas_id().with("correct"), true);
                                d.insert_temp(key, subtract);
                            });
                        }
                    }
                }
                if ui.add_enabled(!next.strokes.is_empty(), egui::Button::new("清除修正")).clicked() {
                    next.strokes.clear();
                }
            });
        }
        let mut fabric_slider=None;
        if next.shape==Shape::Clothes && !next.invert && next.action==Action::Grade{
            let old=next.fabric;
            fabric_slider=crate::studio_ui::wardrobe_controls(ui,&mut next.fabric,"只换衣色 · 保持原款",crate::fabric_picker::Source::Photos(&self.photos,self.current));
            if next.fabric.is_some() && old.is_none(){
                next.protect_hands=lumacore::hands::available();
                next.jacket=false;
            }
        }
        if next.shape==Shape::Clothes && next.include_points.is_empty() && next.fabric.is_none() && !next.invert{
            if ui.checkbox(&mut next.jacket,"扩到肩袖 · 仅单人照").on_hover_text("新增衣领或长袖时，把部分肩部和上臂加入衣物蒙版。请先检查蒙版，必要时用画笔修正。").changed() && next.jacket{
                next.protect_hands=lumacore::hands::available();
            }
        }else{next.jacket=false;}
        if next.shape==Shape::Clothes && next.jacket{
            ui.small(if lumacore::local::wardrobe_model().is_some(){"精细衣物分区 · 先检查肩线与手部"}else{"基础衣物分区 · 可选装精细衣物模型"});
        }
        if next.protect_hands || lumacore::hands::available(){
            ui.checkbox(&mut next.protect_hands,"保护手指与手掌").on_hover_text("在羽化和笔触之后排除已检测到的手部。适合衣物、头发和换景选区。");
        }
        if let Some(control)=fabric_slider {
            #[cfg(test)]
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("fabric-test"), control.rect));
            let discrete=!(control.dragged() || control.drag_started() || control.drag_stopped());
            self.commit_layer(index,next.clone(),&control,discrete);
        }else if next != self.photos[self.current].params.local_layers[index] {
            self.edit_current("修改局部蒙版", false, |p| p.params.local_layers[index] = next.clone());
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme::GAP;
            let width = (ui.available_width() - theme::GAP) * 0.5;
            for (label,cutout) in [("导出蒙版",false), ("透明抠图",true)] {
                if ui.add_sized([width,theme::CONTROL_H],egui::Button::new(label))
                    .on_hover_text("按工作分辨率导出 PNG，使用局部调色和图层叠加前的画面，不含水印与导出增强").clicked() {
                    self.export_selection(index, cutout);
                }
            }
        });
        ui.push_id((photo_id, index), |ui| {
            self.studio_controls(ui,Some(index));
            // Use the same precision editor and one-step drag history as global colour sliders.
            macro_rules! control {
                ($field:ident, $name:literal, $min:expr, $max:expr, $style:expr) => {
                    control!(ui, $field, $name, $min, $max, $style);
                };
                ($target:ident, $field:ident, $name:literal, $min:expr, $max:expr, $style:expr) => {
                    let out = widgets::precision_slider($target, $name, $name, None, None,
                        &mut next.$field, $min, $max, LocalLayer::default().$field, $style);
                    if out.changed || out.drag_started || out.drag_stopped {
                        self.commit_layer(index, next.clone(), &out.response, out.discrete_change);
                    }
                };
            }
            if self.local_canvas_index(ui.ctx()) == Some(index) && correcting(ui.ctx()) {
                control!(brush_radius, "修正笔刷半径", 1.0, 30.0, TrackStyle::Standard);
                control!(brush_feather, "修正笔刷羽化", 0.0, 100.0, TrackStyle::Standard);
            }
            if next.shape == Shape::Radial {
                control!(radius, "半径", 1.0, 100.0, TrackStyle::Standard);
            } else if next.shape == Shape::Brush {
                ui.weak(format!("已有 {} 笔 · 半径和羽化用于下一笔", next.strokes.len()));
                control!(radius, "笔刷半径", 1.0, 30.0, TrackStyle::Standard);
            }
            if next.shape == Shape::Linear {
                control!(angle, "角度", -180.0, 180.0, TrackStyle::Standard);
            }
            if next.shape.is_range() {
                ui.weak(if next.shape == Shape::MagicWand {
                    "选择连通的近似色，跨图时在相同位置重新取色"
                } else { "取样基于局部调色前的画面" });
                if next.shape!=Shape::ColorRange || !next.advanced.point {
                control!(range, "容差", 1.0, 100.0, TrackStyle::Standard);
            }
            }
            if !next.shape.is_automatic() && !next.shape.is_outline() && next.shape != Shape::MagicWand {
                control!(feather, "羽化", 0.0, 100.0, TrackStyle::Standard);
            }
            let has_edge = next.edge_shift != 0. || next.edge_smooth != 0. || next.edge_feather != 0.;
            egui::CollapsingHeader::new("边缘调整").default_open(has_edge).show(ui, |ui| {
                ui.weak("以长边 3000 像素为准，随画幅等比缩放");
                control!(ui, edge_shift, "收缩 / 扩张", -60., 60., TrackStyle::Standard);
                control!(ui, edge_smooth, "边缘平滑", 0., 60., TrackStyle::Standard);
                control!(ui, edge_feather, "边缘羽化", 0., 100., TrackStyle::Standard);
                if ui.add_enabled(has_edge, egui::Button::new("复位边缘")).clicked() {
                    next.edge_shift = 0.;
                    next.edge_smooth = 0.;
                    next.edge_feather = 0.;
                    self.edit_current("复位蒙版边缘", false, |p| p.params.local_layers[index] = next.clone());
                }
            });
            let previous=next.clone();
            if let Err(e)=super::local_pro::advanced(ui,&mut next,index,&self.photos[self.current].params.local_layers){self.status=e;}
            if previous!=next {self.edit_current("局部精调",false,|p|p.params.local_layers[index]=next.clone());}
            control!(opacity, "不透明度", 0., 100., TrackStyle::Standard);
            if next.action != Action::Grade {
                if !matches!(next.action,Action::Remove|Action::Strands) {
                    control!(zoom, "缩放", 100., 300., TrackStyle::Standard);
                    if matches!(next.action, Action::Replace | Action::Sunset | Action::Flare) {
                        control!(offset_x, "水平位置", 0., 100., TrackStyle::Standard);
                    }
                    if matches!(next.action, Action::Replace | Action::Sunset | Action::Flare | Action::Mist) {
                        control!(offset_y, "垂直位置", 0., 100., TrackStyle::Standard);
                    }
                }
                return;
            }
            control!(hue, "色相", -180., 180., TrackStyle::Standard);
            control!(exposure, "曝光", -100.0, 100.0, TrackStyle::Standard);
            control!(contrast, "对比度", -100.0, 100.0, TrackStyle::Standard);
            control!(highlights, "高光", -100.0, 100.0, TrackStyle::Standard);
            control!(shadows, "阴影", -100.0, 100.0, TrackStyle::Standard);
            control!(temperature, "色温", -100.0, 100.0, TrackStyle::Temperature);
            control!(tint, "色调", -100.0, 100.0, TrackStyle::Tint);
            control!(saturation, "饱和度", -100.0, 100.0, TrackStyle::Standard);
        });
    }

    fn commit_layer(&mut self, index: usize, next: LocalLayer, response: &egui::Response, discrete: bool) {
        let photo = &mut self.photos[self.current];
        if response.drag_started() {
            photo.history.begin_drag(photo.snapshot("局部调色"));
        }
        if next != photo.params.local_layers[index] {
            if discrete {
                photo.history.push(photo.snapshot("局部调色"));
            }
            photo.params.local_layers[index] = next;
            photo.mark_recipe_dirty();
            self.last_edit_at = Some(std::time::Instant::now());
            self.autosave_dirty_at = self.last_edit_at;
        }
        if response.drag_stopped() {
            photo.history.end_drag(&photo.snapshot("局部调色"));
        }
    }

    pub(crate) fn local_canvas(&mut self, response: &egui::Response, painter: &egui::Painter, rect: Rect, index: usize) {
        let layer = &self.photos[self.current].params.local_layers[index];
        if layer.shape == Shape::Brush || correcting(&response.ctx) {
            self.paint_local_mask(response, painter, rect, index);
            return;
        }
        let mut layer = layer.clone();
        if response.hover_pos().is_some_and(|p| rect.contains(p)) {
            response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if layer.shape.is_outline() {
            let primary=egui::PointerButton::Primary;
            let released=response.drag_stopped_by(primary);
            if !released && !response.dragged_by(primary){return;}
            let id=canvas_id().with("stroke");
            let mut path=response.ctx.data_mut(|d|d.remove_temp::<Vec<[f32;2]>>(id)).unwrap_or_default();
            let uv=|p:egui::Pos2|{
                let point=(p-rect.min)/rect.size()*100.;
                [point.x.clamp(0.,100.),point.y.clamp(0.,100.)]
            };
            let xy=|[x,y]:[f32;2]|rect.min+rect.size()*Vec2::new(x,y)*0.01;
            if response.drag_started_by(primary) {
                path.clear();
                if let Some(start)=response.ctx.input(|i|i.pointer.press_origin()).filter(|p|rect.contains(*p)){
                    path.push(uv(start));
                }
            }
            if path.is_empty(){return;}
            let lasso=layer.shape==Shape::Lasso;
            if let Some(pos)=response.interact_pointer_pos() {
                let end=uv(pos);
                if !lasso {path.truncate(1);}
                if path.len()<8192 && (released || xy(*path.last().unwrap()).distance(xy(end))>=1.25) {
                    path.push(end);
                }
            }
            if path.len()>1 {
                let r=Rect::from_two_pos(xy(path[0]),xy(path[1]));
                let points=if lasso { path.iter().copied().map(xy).collect() }
                    else if layer.shape==Shape::Ellipse {
                        (0..96).map(|i| r.center()+r.size()*0.5*Vec2::angled(i as f32*std::f32::consts::TAU/96.)).collect()
                    } else {vec![r.left_top(),r.right_top(),r.right_bottom(),r.left_bottom()]};
                let p=painter.with_clip_rect(rect.intersect(painter.clip_rect()));
                p.add(egui::Shape::closed_line(points.clone(),Stroke::new(3.0_f32,Color32::BLACK)));
                p.add(egui::Shape::closed_line(points,Stroke::new(1.3_f32,Color32::WHITE)));
                if released && ((lasso && path.len()>=3)||(!lasso && r.width()>=2. && r.height()>=2.)){
                    self.edit_current("绘制局部选区",false,|p|p.params.local_layers[index].outline=path);
                    self.clear_local_canvas(&response.ctx);
                    return;
                }
            }
            if !released {response.ctx.data_mut(|d|d.insert_temp(id,path));}
            return;
        }
        if layer.shape.is_range() || layer.shape==Shape::DepthRange {
            if !response.clicked_by(egui::PointerButton::Primary) { return; }
            let Some(pos) = response.interact_pointer_pos().filter(|p| rect.contains(*p)) else { return };
            let photo = &self.photos[self.current];
            let source = photo.rendered_spec.filter(|spec| {
                spec.photo_id == photo.id && spec.source_rev == photo.source_rev
                    && spec.crop_rev == photo.crop_rev && spec.recipe_gen == photo.recipe_gen
                    && spec.working_px == self.working_px
            }).and_then(|spec| self.preview.range_input(spec));
            let Some(source) = source else {
                self.status = "请等待预览就绪后再取样".into();
                return;
            };
            let uv = (pos - rect.min) / rect.size();
            let x = ((uv.x * source.w as f32) as usize).min(source.w - 1);
            let y = ((uv.y * source.h as f32) as usize).min(source.h - 1);
            if layer.shape==Shape::DepthRange {
                match lumacore::local::sample_depth(&source,uv.x,uv.y){
                    Ok(value)=>{
                        self.edit_current("吸取相对深度",false,|p|{
                            p.params.local_layers[index].advanced.depth=[(value-10.).max(0.),(value+10.).min(100.)];
                        });
                        self.status=format!("取样深度 {value:.1} · 0 为最远，100 为最近");
                        self.clear_local_canvas(&response.ctx);
                    }
                    Err(reason)=>self.note(reason),
                }
                return;
            }
            let sample = source.get(y * source.w + x).map(|c| (c * 255.0).round() as u8);
            self.edit_current("局部蒙版取样", false, |p| {
                let mask = &mut p.params.local_layers[index];
                if mask.shape==Shape::ColorRange && mask.sample!=Some(sample) {
                    let mut colors=std::mem::take(&mut mask.sample_points);
                    if let Some(old)=mask.sample{colors.push(old);}
                    let levels=&mut mask.advanced.sample_strength;
                    levels.resize(colors.len(),100);
                    let level=colors.iter().position(|v|*v==sample).map(|i|{
                        colors.remove(i);levels.remove(i)
                    }).unwrap_or(100);
                    if colors.len()>=12{colors.remove(0);levels.remove(0);}
                    levels.push(level);
                    if levels.iter().all(|v|*v==100){levels.clear();}
                    mask.sample_points=colors;
                }
                mask.sample = Some(sample);
                if mask.shape == Shape::MagicWand {
                    mask.x = (x as f32 + 0.5) * 100. / source.w as f32;
                    mask.y = (y as f32 + 0.5) * 100. / source.h as f32;
                }
            });
            self.clear_local_canvas(&response.ctx);
            self.status = format!("已取样 · RGB {} / {} / {} · 颜色样本 {} 个", sample[0], sample[1], sample[2], self.photo().map(|p|1+p.params.local_layers[index].sample_points.len()).unwrap_or(0));
            return;
        }
        if response.drag_started() || response.dragged() || response.clicked() || response.drag_stopped() {
            if let Some(p) = response.interact_pointer_pos().filter(|p| rect.contains(*p)) {
                layer.x = (p.x - rect.left()) / rect.width() * 100.0;
                layer.y = (p.y - rect.top()) / rect.height() * 100.0;
            }
            self.commit_layer(index, layer.clone(), response, response.clicked());
        }
        let center = rect.min + rect.size() * Vec2::new(layer.x, layer.y) * 0.01;
        let unit = rect.width().min(rect.height()) * 0.01;
        let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
        for stroke in [Stroke::new(2.5_f32, Color32::from_black_alpha(140)), Stroke::new(1.0_f32, Color32::WHITE)] {
            if layer.shape == Shape::Radial {
                let radius = unit * layer.radius.clamp(1.0, 100.0);
                painter.circle_stroke(center, radius, stroke);
                let inner = radius * (1.0 - layer.feather.clamp(0.0, 100.0) * 0.01);
                if inner > 5.0 && radius - inner > 2.0 {
                    painter.circle_stroke(center, inner, stroke);
                }
            } else {
                let normal = Vec2::angled(layer.angle.to_radians());
                let span = normal.rot90() * rect.size().length();
                for sign in [-0.5, 0.5] {
                    let point = center + normal * (sign * unit * layer.feather.clamp(0.0, 100.0));
                    painter.line_segment([point - span, point + span], stroke);
                }
            }
        }
        painter.circle_filled(center, 5.5, Color32::BLACK);
        painter.circle_stroke(center, 5.5, Stroke::new(1.5_f32, Color32::WHITE));
        painter.circle_filled(center, 2.5, theme::ACCENT_HOVER);
    }

    fn paint_local_mask(&mut self, response: &egui::Response, painter: &egui::Painter, rect: Rect, index: usize) {
        let photo = &self.photos[self.current];
        let layer = &photo.params.local_layers[index];
        let key = egui::Id::new(("local-selection", photo.id.0)).with(("erase", index));
        let adjust = layer.shape != Shape::Brush;
        let erase = (adjust || !layer.strokes.is_empty()) && response.ctx.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
        let id = canvas_id().with("stroke");
        let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
        let radius = (if adjust { layer.brush_radius } else { layer.radius }).clamp(0.2, 30.0);
        let feather = if adjust { layer.brush_feather } else { layer.feather };
        let px = radius * rect.width().min(rect.height()) * 0.01;
        let color = if erase { Color32::from_rgb(255, 131, 105) } else { theme::ACCENT_HOVER };
        if let Some(pos) = response.hover_pos().filter(|p| rect.contains(*p)) {
            response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            painter.circle_stroke(pos, px, (2.5, Color32::BLACK));
            painter.circle_stroke(pos, px, (1.2, color));
        }
        let primary = egui::PointerButton::Primary;
        let release = response.drag_stopped_by(primary) || response.clicked_by(primary);
        let dragging = response.dragged_by(primary);
        if !release && !dragging { return; }
        let mut points = response.ctx.data_mut(|d| d.remove_temp::<Vec<[f32; 2]>>(id)).unwrap_or_default();
        if response.drag_started_by(primary) || response.clicked_by(primary) { points.clear(); }
        let origin = response.ctx.input(|i| i.pointer.press_origin());
        let pixel = |[x, y]: [f32; 2]| rect.min + rect.size() * Vec2::new(x, y) * 0.01;
        for p in [origin.filter(|_| points.is_empty()), response.interact_pointer_pos()].into_iter().flatten() {
            if rect.contains(p) && points.last().is_none_or(|&prev| pixel(prev).distance(p) >= 0.8) {
                let n = (p - rect.min) / rect.size() * 100.0;
                points.push([n.x, n.y]);
            }
        }
        if points.is_empty() { return; }
        let tint = color.linear_multiply(0.37);
        painter.circle_filled(pixel(points[0]), px, tint);
        for segment in points.windows(2) {
            painter.line_segment([pixel(segment[0]), pixel(segment[1])], (2.0 * px, tint));
        }
        if release {
            let stroke = BrushStroke { radius, feather, erase, points };
            self.edit_current(if erase { "擦除蒙版" } else { "绘制蒙版" }, false, |p| {
                p.params.local_layers[index].strokes.push(stroke);
            });
        } else {
            response.ctx.data_mut(|d| d.insert_temp(id, points));
        }
    }
}
