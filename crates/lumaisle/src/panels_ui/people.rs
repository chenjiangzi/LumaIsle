//! Per-face recipes belong to the photo and keep their own geometry and history.
use eframe::egui;
#[path="face_guard.rs"]
mod face_guard;
use lumacore::people::{EyeReference, FaceEdit};
use crate::{gui::App, widgets::{self, TrackStyle}};

// The clipboard only lives in this GUI session. The project stores eye
// pixels once the user has explicitly confirmed the target, never a path.
#[derive(Clone)]
struct BlinkSource {
    id: u64,
    name: String,
    patches: Result<EyeReference,String>,
}

impl App {
    pub(super) fn individual_faces(&mut self, ui:&mut egui::Ui, query:&str) {
        if !query.is_empty() && !["分人精修","单人","多人","生成式人像修复","发缝补全","保纹匀肤","额纹减淡","遮挡保护","手绘保护区","手指与掌心保护","镜框与镜片保护","磨皮","提亮","油光",
            "头发反重力","发顶蓬松","两侧蓬松","发际线填补","发量","补刘海","补缺发","hair_lift","hair_sides","hairline_fill",
            "闭眼修复","参考睁眼","眼睛开合","自然微笑","牙齿齐整","牙齿细节","双下巴","下颌褶痕",
            "blink_repair","eye_open","smile","teeth_even","teeth_detail","chin_crease",
            "阴影","下颌","眼睛","脸型","瘦脸","牙齿","唇色","腮红","眉色","妆容","gfpgan","lama",
            "面部消红","唇纹修整","牙齿去黄","眼白祛红血丝","眼神光","redness","lip_texture",
            "teeth_yellow","sclera_clear","catchlight","眼瞳亮度","眼白亮度","眼神光位置","双眼联动","同人同步"]
            .iter().any(|s|s.contains(query)) { return; }
        let count=self.photo().map_or(0,|p|p.liquify.faces.len());
        let focus=self.focus_group==Some(10);
        let (_,reset,header)=widgets::section_header_with_reset(ui,"people","分人精修",None,count,count>0,
            focus || !query.is_empty(),|ui| self.person_controls(ui));
        if focus {header.scroll_to_me(Some(egui::Align::TOP));}
        if reset && count>0 {
            self.edit_current("复位所有分人精修",false,|p|p.liquify.faces.clear());
        }
    }

    #[cfg(test)]
    pub(crate) fn draw_shield_for_test(&mut self, ui:&mut egui::Ui) {
        self.person_controls(ui);
    }

    fn person_controls(&mut self, ui:&mut egui::Ui) {
        let Some(p)=self.photo() else {ui.weak("导入照片后识别人物");return;};
        let id=p.id.0;
        let slot=egui::Id::new(("individual-slot",id));
        let crop=p.crop;
        let faces=&p.liquify.faces;
        let found=p.active_face_idx.and_then(|i|p.detected_faces.get(i).map(|f|(i,f.bbox)));
        let mut current=found.and_then(|(_,bbox)|faces.iter().position(|e|e.matches(bbox)));
        if found.is_some() && p.detected_faces.len()>1 {
            let mut next=None;
            ui.horizontal_wrapped(|ui| {
                for (i,f) in p.detected_faces.iter().enumerate() {
                    let modified=faces.iter().any(|e|e.matches(f.bbox) && e.active());
                    let label=format!("人物 {}{}",i+1,if modified { " ·" } else { "" });
                    if ui.selectable_label(p.active_face_idx==Some(i),label).clicked() { next=Some(i); }
                }
            });
            if let Some(i)=next { self.select_detected_face(i);return; }
        }
        if found.is_none() && !faces.is_empty() {
            let mut i=ui.ctx().data(|d|d.get_temp::<usize>(slot)).unwrap_or(0).min(faces.len()-1);
            ui.horizontal_wrapped(|ui| {
                for n in 0..faces.len() {
                    ui.selectable_value(&mut i,n,format!("人物 {}",n+1));
                }
            });
            ui.ctx().data_mut(|d|d.insert_temp(slot,i));
            current=Some(i);
        }
        let number=found.map(|(n,_)|n).or(current).unwrap_or(0);
        let mut edit=if let Some(i)=current {
            faces[i].clone()
        } else if let Some((_,bbox))=found {
            FaceEdit{bbox,frame:crop,..Default::default()}
        } else {
            ui.weak("识别后为每张脸单独设置美肤、脸型与妆容");
            let detecting=self.faces_task.is_some();
            let label=if detecting {"正在识别…"} else {"识别人脸"};
            if ui.add_enabled(!detecting,egui::Button::new(label)).clicked() {
                self.start_faces_detect();
            }
            return;
        };
        let paused=faces.iter().enumerate().find(|(_,e)|e.paused).map(|(i,_)|i);
        let mut remove=false;
        let mut toggle=false;
        ui.horizontal(|ui| {
            ui.strong(format!("人物 {}",number+1));
            toggle=ui.add_enabled(current.is_some()&&!edit.paused,egui::Checkbox::new(&mut edit.enabled,"启用")).changed();
            remove=ui.add_enabled(current.is_some(),egui::Button::new("复位此人")).clicked();
        });
        if let Some(i)=current {
            if remove {
                self.edit_current("复位此人",false,|p| {p.liquify.faces.remove(i);});
                return;
            }
            if toggle {
                self.edit_current("开关分人精修",false,|p|p.liquify.faces[i].enabled=edit.enabled);
            }
        }
        if let Some(i)=paused {
            ui.weak("构图已变，旧人脸设置已暂停。可撤销裁切或重新绑定。");
            if let Some((_,bbox))=found {
                if current.is_none() && ui.button(format!("重新绑定人物 {} 并清除旧保护笔触",i+1)).clicked() {
                    self.edit_current("重新绑定人物",false,|p|{
                        let old=&mut p.liquify.faces[i];
                        old.frame=crop;old.bbox=bbox;old.paused=false;old.shield.clear();
                    });
                    return;
                }
            }
        }
        if !edit.enabled || edit.paused { return; }
        let ready=edit.active() && self.photos.len()>1 && edit.eye_reference.is_none();
        if ui.add_enabled(ready,egui::Button::new("同人同步…").min_size(egui::vec2(ui.available_width(),crate::theme::CONTROL_H)))
            .on_hover_text("在其他可见照片中查找匹配人脸，经勾选后才同步当前人物的精修参数")
            .on_disabled_hover_text(if edit.eye_reference.is_some() {"含参考眼部图块，移除后可进行同人同步"} else {"先导入多张照片，再调整当前人物的参数"}).clicked() {
            self.start_face_sync(edit.clone());
        }
        let mut changed=false;
        let mut drag_start=false;
        let mut drag_stop=false;
        let mut discrete=false;
        let mut action="分人精修";
        ui.push_id((id,number),|ui| {
            macro_rules! slider {
                ($field:ident,$label:literal,$min:expr) => {{
                    let s=widgets::precision_slider(ui,stringify!($field),$label,None,None,
                        &mut edit.$field,$min,100.,0.,TrackStyle::Standard);
                    if s.changed || s.drag_started || s.drag_stopped {
                        changed|=s.changed;
                        drag_start|=s.drag_started;
                        drag_stop|=s.drag_stopped;
                        discrete|=s.discrete_change;
                        action=$label;
                    }
                }};
            }
            widgets::sub_label(ui,"人物保护",None);
            if ui.add_enabled(lumacore::local::segmentation_model().is_some()||edit.protect_occlusion,
                egui::Checkbox::new(&mut edit.protect_occlusion,"遮挡保护 · 手部与头发"))
                .on_hover_text("使用人脸局部语义蒙版保护遮挡物。若发际线、眼镜附近的效果偏弱，可取消并放大复核。").changed(){
                changed=true;discrete=true;action="遮挡保护";
            }
            if (lumacore::hands::available() || edit.protect_hands)
                && ui.checkbox(&mut edit.protect_hands,"手指与掌心保护").on_hover_text("按 21 个手部关键点保护面前的手。用于面部精修，无法覆盖所有物品和手臂。").changed(){
                changed=true;discrete=true;action="手部保护";
            }
            if (lumacore::eyewear::available() || edit.protect_glasses)
                && ui.checkbox(&mut edit.protect_glasses,"镜框与镜片保护")
                    .on_hover_text("仅在人脸两侧均识别到可靠镜片时保护眼镜。侧脸、无框眼镜或强反光可用手绘保护区补充。").changed(){
                changed=true;discrete=true;action="眼镜保护";
            }
            if face_guard::editor(ui,&self.photos[self.current],&mut edit,self.panel_query.contains("手绘")){
                changed=true;discrete=true;action="手绘人物保护";
            }
            if self.panel_query.contains("手绘") { return; }
            widgets::sub_label(ui,"五官细节",None);
            slider!(smile,"自然微笑",-100.);
            slider!(eye_open,"眼睛开合",0.);
            slider!(teeth_even,"牙齿齐整",0.);
            slider!(teeth_detail,"牙齿细节",-100.);
            slider!(chin_crease,"下颌褶痕",0.);
            ui.weak("牙齿齐整只修整露出的齿缘。双下巴可配合下颌收紧。");
            egui::CollapsingHeader::new("闭眼修复 · 同人参考")
                .default_open(edit.eye_reference.is_some()).show(ui,|ui| {
                    if self.blink_controls(ui,id,number,&mut edit) {
                        changed=true;
                        discrete=true;
                        action="闭眼修复";
                    }
                });
            if edit.eye_reference.is_some() { slider!(blink_repair,"睁眼融合",0.); }
            slider!(redness,"面部消红",0.);
            slider!(lip_texture,"唇纹修整",0.);
            slider!(teeth_yellow,"牙齿去黄",0.);
            slider!(sclera_clear,"眼白祛红血丝",0.);
            let mut linked=!edit.eyes_unlinked;
            if ui.checkbox(&mut linked,"双眼联动").changed() {
                edit.eyes_unlinked=!linked;
                edit.right_catchlight=edit.catchlight;
                edit.right_iris_light=edit.iris_light;
                edit.right_sclera_light=edit.sclera_light;
                changed=true; discrete=true; action="双眼联动";
            }
            if !linked {widgets::sub_label(ui,"画面左眼",None);}
            slider!(catchlight,"眼神光",0.);
            slider!(iris_light,"眼瞳亮度",-100.);
            slider!(sclera_light,"眼白亮度",-100.);
            if !linked {
                widgets::sub_label(ui,"画面右眼",None);
                slider!(right_catchlight,"右侧眼神光",0.);
                slider!(right_iris_light,"右侧眼瞳亮度",-100.);
                slider!(right_sclera_light,"右侧眼白亮度",-100.);
            }
            if edit.catchlight>0. || (!linked && edit.right_catchlight>0.) {
                widgets::sub_label(ui,"眼神光位置",None);
                slider!(catchlight_x,"水平位置",-100.);
                slider!(catchlight_y,"垂直位置",-100.);
            }
            widgets::sub_label(ui,"生成修复",None);
            ui.horizontal_wrapped(|ui|{
                use crate::subscription::Portrait;
                if ui.button("Gemini 补发").clicked(){self.portrait_edit(Portrait::Hair,Some(edit.bbox));}
                if ui.button("面部去遮挡").clicked(){self.portrait_edit(Portrait::Occlusion,Some(edit.bbox));}
            });
            let has_model=lumacore::face_restore::model_path().is_some();
            if has_model { slider!(restore,"生成式人像修复",0.); }
            else { ui.weak("缺少 gfpgan_1.4.onnx"); }
            let has_fill=lumacore::repair::inpaint_model().is_some();
            if has_fill { slider!(hair_fill,"发缝补全",0.); }
            else { ui.weak("缺少 LaMa 模型"); }
            ui.weak("生成可能改变五官细节，发缝补全适合深色头发");
            widgets::sub_label(ui,"头发反重力",None);
            ui.horizontal(|ui| {
                let width=(ui.available_width()-crate::theme::GAP)*0.5;
                ui.spacing_mut().item_spacing.x=crate::theme::GAP;
                for (label,bangs) in [("补刘海…",true),("补缺发…",false)] {
                    if ui.add_sized([width,crate::theme::CONTROL_H],egui::Button::new(label)).clicked() {
                        self.hair_studio(ui.ctx(),edit.bbox,bangs);
                    }
                }
            });
            if lumacore::local::segmentation_model().is_some() {
                slider!(hair_lift,"发顶蓬松",0.);
                slider!(hair_sides,"两侧蓬松",0.);
                slider!(hairline_fill,"发际线填补",0.);
                ui.weak("沿用原有发丝纹理。小脸、遮挡或无可用发丝时可能无变化。");
            } else { ui.weak("缺少 selfie_multiclass.onnx"); }
            widgets::sub_label(ui,"肤质与光影",None);
            slider!(smooth,"柔和磨皮",0.);
            slider!(pore_balance,"保纹匀肤",0.);
            slider!(forehead_lines,"额纹减淡",0.);
            slider!(brighten,"肤色提亮",0.);
            slider!(shadow,"淡化阴影",0.);
            slider!(shine,"抑制油光",0.);
            widgets::sub_label(ui,"轮廓与五官",None);
            slider!(slim,"瘦脸",-100.);
            slider!(eye_size,"眼睛大小",-100.);
            slider!(jaw,"下颌收紧",0.);
            slider!(eyes,"眼部清晰度",0.);
            slider!(teeth,"牙齿美白",0.);
            widgets::sub_label(ui,"自然妆容",None);
            slider!(lips,"唇色",0.);
            slider!(blush,"腮红",0.);
            slider!(brows,"眉色",0.);
        });
        let photo=&mut self.photos[self.current];
        if drag_start { photo.history.begin_drag(photo.snapshot(action)); }
        if changed {
            if discrete { photo.history.push(photo.snapshot(action)); }
            if let Some(i)=current { photo.liquify.faces[i]=edit; }
            else { photo.liquify.faces.push(edit); }
            photo.mark_recipe_dirty();
            self.last_edit_at=Some(std::time::Instant::now());
            self.autosave_dirty_at=self.last_edit_at;
        }
        if drag_stop {photo.history.end_drag(&photo.snapshot(action));}
    }

    fn blink_controls(&self,ui:&mut egui::Ui,id:u64,number:usize,edit:&mut FaceEdit)->bool {
        let key=egui::Id::new("portrait-open-eyes");
        let pending=key.with("pending");
        let busy=ui.ctx().data(|d|d.get_temp::<bool>(pending)).unwrap_or(false);
        let mut changed=false;
        ui.weak("先在睁眼照中采集双眼，再切换到同一人的闭眼照。请选角度、光线相近的照片。");
        if ui.add_enabled(!busy,egui::Button::new(if busy {"采集中…"}else{"采集当前人物的睁眼参考"})).clicked() {
            let photo=&self.photos[self.current];
            let path=photo.path.clone();
            let cached=photo.mem_source.clone();
            let bbox=edit.bbox;
            let frame=photo.crop;
            let ctx=ui.ctx().clone();
            let name=format!("{} · 人物 {}",path.file_name().unwrap_or_default().to_string_lossy(),number+1);
            ctx.data_mut(|d|{d.remove::<BlinkSource>(key);d.insert_temp(pending,true);});
            std::thread::spawn(move|| {
                let patches=(|| {
                    let source=match cached {
                        Some(img)=>img,
                        None=>std::sync::Arc::new(lumacore::io::load(&path)?),
                    };
                    if source.img.n()>60_000_000 {return Err("参考照片超过 6000 万像素".into());}
                    if frame.is_identity() {EyeReference::capture(&source.img,bbox)}
                    else {EyeReference::capture(&frame.apply(&source.img),bbox)}
                })();
                ctx.data_mut(|d|{
                    d.remove::<bool>(pending);
                    d.insert_temp(key,BlinkSource{id,name,patches});
                });
                ctx.request_repaint();
            });
        }
        if let Some(source)=ui.ctx().data(|d|d.get_temp::<BlinkSource>(key)) {
            match source.patches {
                Err(err)=>{ui.colored_label(crate::theme::current(ui.ctx()).status_err,err);}
                Ok(patches)=>{
                    ui.add(egui::Label::new(source.name).truncate());
                    ui.weak("应用后，工程和暂存会包含两枚眼部图块。");
                    if ui.add_enabled(id!=source.id,egui::Button::new("确认同一人，应用参考"))
                        .on_disabled_hover_text("请切换到另一张照片").clicked() {
                        edit.eye_reference=Some(patches);
                        edit.blink_repair=100.;
                        edit.blink_side=0;
                        changed=true;
                    }
                }
            }
            if ui.small_button("清空临时参考").clicked(){ui.ctx().data_mut(|d|d.remove::<BlinkSource>(key));}
        }
        if edit.eye_reference.is_some() {
            let mut side=usize::from(edit.blink_side.min(3));
            if widgets::segmented_tabs(ui,&["自动","画面左","画面右","双眼"],&mut side) {
                edit.blink_side=side as u8;
                changed=true;
            }
            ui.weak("自动只处理疑似闭眼。未命中时可指定一侧，请复核视线和眼睑。");
            if ui.button("移除此人参考").clicked() {
                edit.eye_reference=None;
                edit.blink_repair=0.;
                edit.blink_side=0;
                changed=true;
            }
        }
        changed
    }
}
