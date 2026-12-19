//! Reference reuse and non-destructive local refinements after download.
use super::{App,Desk,Done,Photo,Portrait,Preview,Provider,Task,exchange::{self,ReferenceKind}};
use crate::theme;
use eframe::egui::{self,Color32,Pos2,Rect,Vec2};
use lumacore::local::BrushStroke;
use std::{path::PathBuf,sync::Arc};

pub(super) struct Style {
    pub image:Arc<exchange::Reference>,
    preview:Preview,
    pub prompt:String,
}

fn purpose(kind:Portrait)->Option<ReferenceKind>{
    match kind {
        Portrait::Outfit=>Some(ReferenceKind::Outfit),
        Portrait::Background=>Some(ReferenceKind::Background),
        _=>None,
    }
}
impl Desk {
    pub(super) fn library_page(&mut self,ui:&mut egui::Ui,app:&App){
        crate::widgets::segmented_tabs(ui,&["服装","布景"],&mut self.library_kind);
        let (kind,portrait)=if self.library_kind==0{(ReferenceKind::Outfit,Portrait::Outfit)}
            else{(ReferenceKind::Background,Portrait::Background)};
        if ui.button("导入本地参考图…").on_hover_text("可选择先前导出的 layer.png，确认后命名收藏").clicked(){
            if let Some(path)=rfd::FileDialog::new().add_filter("参考图",&["png","jpg","jpeg","webp"]).pick_file(){
                let text=if self.library_return==1 && kind==ReferenceKind::Outfit {self.pose_prompt.clone()}
                    else if self.series_kind()==Some(kind){self.prompt.clone()}
                    else{portrait.styles()[0].1.into()};
                self.load_reference(kind,path,text);
            }
        }
        if let Some(style)=self.style.as_mut().filter(|style|style.image.kind==kind){
            style.preview.draw(ui,"当前参考",ui.available_width(),110.);
            ui.add(egui::TextEdit::multiline(&mut style.prompt).desired_rows(2)
                .desired_width(f32::INFINITY).char_limit(700).hint_text("一起收藏的编辑要求"));
        }
        let prompt=self.style.as_ref().filter(|style|style.image.kind==kind).map_or("",|style|style.prompt.as_str());
        if let Some((path,text))=self.wardrobe.ui(ui,kind,self.style.as_ref().filter(|s|s.image.kind==kind),prompt){
            let back=self.library_return==1 && kind==ReferenceKind::Outfit;
            if !back && self.review.is_some(){
                self.error=Some("请先回到单张修图，完成当前成片或点「新任务」再应用参考。".into());
                return;
            }
            self.provider=Provider::GeminiApp;
            if back{
                if !text.trim().is_empty(){self.pose_prompt=text;}
                self.page=1;
                self.load_reference(kind,path,self.pose_prompt.clone());
            }else{
                if let Some(photo)=app.photo(){
                    if self.series_kind()!=Some(kind) || self.photo!=Some(photo.id){
                        self.choose_portrait(photo,portrait,None);
                    }
                }else{
                    self.error=Some("导入照片后即可应用参考。".into());
                    return;
                }
                if !text.trim().is_empty(){self.prompt=text;}
                self.page=0;
                self.load_style(kind,path);
            }
        }
    }

    pub(super) fn poses_page(&mut self,ui:&mut egui::Ui,app:&mut App){
        ui.horizontal_wrapped(|ui|{
            ui.strong("同款服装");
            if ui.button("选择参考图…").clicked(){
                if let Some(path)=rfd::FileDialog::new().add_filter("服装图片",&["png","jpg","jpeg","webp"]).pick_file(){
                    self.load_reference(ReferenceKind::Outfit,path,self.pose_prompt.clone());
                }
            }
            if ui.button("打开服装库").clicked(){
                self.page=2;self.library_kind=0;self.library_return=1;
            }
        });
        if let Some(style)=self.style.as_mut().filter(|s|s.image.kind==ReferenceKind::Outfit){
            style.preview.draw(ui,"当前服装参考",ui.available_width(),108.);
            if !style.prompt.is_empty() && self.pose_prompt!=style.prompt && ui.small_button("沿用参考图的要求").clicked(){
                self.pose_prompt=style.prompt.clone();
            }
        }else{
            ui.weak("支持上次导出的透明服装图层，也可从参考库选择。");
        }
        ui.add(egui::TextEdit::multiline(&mut self.pose_prompt).desired_rows(2)
            .desired_width(f32::INFINITY).char_limit(700).hint_text("本组换装要求"));
        let tasks=self.poses.ui(ui,app,self.style.as_ref(),&self.pose_prompt);
        if let Some(tasks)=tasks{
            let mut count=0;
            for (dir,stamp,name) in tasks{
                match self.queue.add(dir,Some(stamp),name){
                    Ok(_)=>count+=1,
                    Err(err)=>self.error=Some(err),
                }
            }
            if count>0{
                self.info=format!("已准备 {count} 张。请在队列中逐张核对附件，尚未发送。");
                self.page=3;
            }
        }
    }

    pub(super) fn can_continue_series(&self)->bool{
        self.series_kind().is_some_and(|kind|self.style.as_ref().is_some_and(|style|style.image.kind==kind)) &&
            self.review.as_ref().is_none_or(|review|review.output.is_some() && !review.refine.dirty())
    }

    pub(super) fn next_in_series(&mut self,app:&mut App){
        if !self.can_continue_series() || self.busy(){return;}
        let previous=app.current;
        app.step_photo(1);
        if previous==app.current{return;}
        self.review=None;
        if let Some(photo)=app.photo(){self.change_photo(photo);}
    }

    pub(super) fn series_kind(&self)->Option<ReferenceKind>{
        if self.provider!=Provider::GeminiApp || self.scope!=3{return None;}
        purpose(self.guide.as_ref()?.kind)
    }

    pub(super) fn change_photo(&mut self,p:&Photo){
        let previous=self.guide.as_ref().map(|g|g.kind);
        let active=self.series_kind().is_some_and(|k|self.style.as_ref().is_some_and(|s|s.image.kind==k));
        let first=self.photo.is_none();
        let old_prompt=std::mem::take(&mut self.prompt);
        self.guide=None;
        self.scope=0;
        self.index=0;
        self.photo=Some(p.id);
        self.error=None;
        self.info.clear();
        if let Some(kind)=previous.filter(|_|first || active){
            self.choose_portrait(p,kind,None);
            if active && !old_prompt.is_empty(){self.prompt=old_prompt;}
            if active {self.info="已沿用同组参考。请重新选择当前照片的人物或范围。".into();}
        }
    }

    pub(super) fn load_style(&mut self,kind:ReferenceKind,path:PathBuf){
        self.load_reference(kind,path,self.prompt.clone());
    }

    fn load_reference(&mut self,kind:ReferenceKind,path:PathBuf,prompt:String){
        self.start("提取同组参考",move |cancel|{
            let image=exchange::Reference::open(&path,kind)?;
            if cancel.load(std::sync::atomic::Ordering::Relaxed){return Err("已取消载入参考".into());}
            let preview=Preview::new(lumacore::io::decode(image.bytes())?.img);
            Ok(Done::Style(Style{image:Arc::new(image),preview,prompt}))
        });
    }

    pub(super) fn style_controls(&mut self,ui:&mut egui::Ui) {
        let Some(kind)=self.series_kind() else{return};
        let matching=self.style.as_ref().is_some_and(|s|s.image.kind==kind);
        let mut clear=false;
        let mut load=false;
        ui.horizontal_wrapped(|ui|{
            ui.label(if kind==ReferenceKind::Outfit{"同组服装"}else{"同组场景"});
            load=ui.button(if matching{"更换参考…"}else{"选择参考图…"}).clicked();
            if matching {
                clear=ui.button("移除").clicked();
                ui.weak("随本组换片沿用");
            }else{ui.weak("可选 · 作为第 3 张图");}
        });
        if clear{self.style=None;}
        if load{
            if let Some(path)=rfd::FileDialog::new().set_title("选择服装或场景参考图，也可选择上次的 layer.png")
                .add_filter("参考图",&["png","jpg","jpeg","webp"]).pick_file(){
                self.load_style(kind,path);
            }
        }
        if let Some(style)=self.style.as_mut().filter(|s|s.image.kind==kind){
            ui.horizontal_top(|ui|{
                ui.allocate_ui_with_layout(Vec2::new(114.,96.),egui::Layout::top_down(egui::Align::Center),|ui|style.preview.draw(ui,"参考",114.,72.));
                ui.vertical(|ui|{
                    ui.weak("这张参考图也会发送。请检查是否包含其他人或私密内容。");
                    if !style.prompt.is_empty() && self.prompt!=style.prompt && ui.small_button("恢复同组要求").clicked(){
                        self.prompt=style.prompt.clone();
                    }
                });
            });
        }
    }
}

pub(super) struct EdgeEditor{
    current:exchange::Refine,
    applied:exchange::Refine,
    zoom:f32,
    center:Vec2,
    radius:f32,
    mode:usize,
    path:Vec<[f32;2]>,
}

impl Default for EdgeEditor{
    fn default()->Self{
        Self{current:Default::default(),applied:Default::default(),zoom:1.,center:Vec2::splat(0.5),
            radius:0.45,mode:0,path:Vec::new()}
    }
}

impl EdgeEditor{
    pub fn settings(&self,center_crop:bool)->exchange::Refine{
        exchange::Refine{center_crop,..self.current.clone()}
    }
    pub fn commit(&mut self){self.applied=self.current.clone();}
    pub fn dirty(&self)->bool{self.current!=self.applied || !self.path.is_empty()}

    pub fn draw(&mut self,ui:&mut egui::Ui,preview:&mut Preview,task:&Task,source:Option<&mut Preview>,h:f32)->bool{
        let mut apply=false;
        ui.horizontal_wrapped(|ui|{
            ui.label("回图匹配");
            ui.add(egui::Slider::new(&mut self.current.match_light,0..=100).suffix("%"))
                .on_hover_text("在未选中的背景取样，只校正回图里的整体色偏和亮度偏移，不改变保护区。");
            if ui.small_button("自动匹配").clicked(){self.current.match_light=85;}
        });
        let clothing=source.filter(|_|task.reference==Some(ReferenceKind::Outfit))
            .map(|p|(&p.frame,&mut p.texture));
        crate::studio_ui::fabric_controls(ui,&mut self.current.fabric,crate::fabric_picker::Source::Outfit(clothing));
        ui.horizontal_wrapped(|ui|{
            ui.label("边缘融合");
            ui.add(egui::Slider::new(&mut self.current.amount,0..=100).suffix("%"));
            if ui.small_button("复位").clicked(){self.current=Default::default();self.path.clear();}
        });
        ui.horizontal_wrapped(|ui|{
            for (i,name) in ["查看","补边","还原底图"].iter().enumerate(){
                if ui.selectable_value(&mut self.mode,i,*name).changed(){self.path.clear();}
            }
            if self.mode!=0{ui.add(egui::DragValue::new(&mut self.radius).speed(0.05).range(0.2..=6.).suffix("%"));}
            if ui.add_enabled(!self.current.strokes.is_empty(),egui::Button::new("撤一笔")).clicked(){self.current.strokes.pop();}
            if ui.small_button("−").clicked(){self.zoom=(self.zoom/1.6).max(1.);}
            if ui.small_button("＋").clicked(){self.zoom=(self.zoom*1.6).min(12.);}
            ui.small(format!("{:.0}%",self.zoom*100.));
        });
        let tex=preview.texture.get_or_insert_with(||ui.ctx().load_texture(
            "edge-preview",preview.frame.clone(),egui::TextureOptions::LINEAR));
        let dims=Vec2::new(ui.available_width(),(h*1.75).clamp(165.,308.));
        let (view,response)=ui.allocate_exact_size(dims,egui::Sense::click_and_drag());
        let size=tex.size_vec2();
        let size=size*(dims.x/size.x).min(dims.y/size.y)*self.zoom;
        let half=(dims/size*0.5).min(Vec2::splat(0.5));
        if response.dragged_by(egui::PointerButton::Secondary) || self.mode==0 && response.dragged(){
            self.center-=response.drag_delta()/size;
        }
        self.center=self.center.clamp(half,Vec2::splat(1.)-half);
        let rect=Rect::from_min_size(view.center()-self.center*size,size);
        let painter=ui.painter().with_clip_rect(view.intersect(ui.clip_rect()));
        painter.rect_filled(view,theme::RADIUS,Color32::from_gray(20));
        painter.image(tex.id(),rect,Rect::from_min_max(Pos2::ZERO,Pos2::new(1.,1.)),Color32::WHITE);
        let [x,y,w,hh]=task.rect;
        let uv=|x,y|rect.min+size*Vec2::new(x as f32/task.width as f32,y as f32/task.height as f32);
        let area=Rect::from_min_max(uv(x,y),uv(x+w,y+hh)).intersect(view);
        let xy=|p:[f32;2]|rect.min+size*Vec2::from(p)*0.01;
        let unit=size.x.min(size.y)*0.01;
        if self.mode!=0{
            painter.rect_stroke(area,1.,(1.,Color32::LIGHT_BLUE),egui::StrokeKind::Inside);
            if let Some(point)=response.hover_pos().filter(|p|area.contains(*p)){
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                painter.circle_stroke(point,unit*self.radius,(1.,Color32::WHITE));
            }
            let primary=egui::PointerButton::Primary;
            let release=response.drag_stopped_by(primary)||response.clicked_by(primary);
            let percent=|p:Pos2|{
                let q=((p-rect.min)/size*100.).clamp(Vec2::ZERO,Vec2::splat(100.));
                [q.x,q.y]
            };
            if response.drag_started_by(primary)||response.clicked_by(primary){
                self.path.clear();
                if let Some(p)=ui.input(|i|i.pointer.press_origin()).filter(|p|area.contains(*p)){self.path.push(percent(p));}
            }
            if response.dragged_by(primary)||release{
                if let Some(p)=response.interact_pointer_pos().filter(|p|area.contains(*p)){
                    if self.path.last().is_none_or(|last|xy(*last).distance(p)>0.5){self.path.push(percent(p));}
                }
            }
            if release && !self.path.is_empty() {
                self.current.strokes.push(BrushStroke{radius:self.radius,feather:55.,erase:self.mode==2,
                    points:std::mem::take(&mut self.path)});
            }
            if !ui.input(|i|i.pointer.primary_down()){self.path.clear();}
        }
        if self.dirty(){
            let draw=|points:&[[f32;2]],radius:f32,erase:bool|{
                let c=if erase {Color32::from_rgba_unmultiplied(57,151,255,130)}else{Color32::from_rgba_unmultiplied(255,90,72,125)};
                if let Some(p)=points.first(){painter.circle_filled(xy(*p),radius*unit,c);}
                for pair in points.windows(2){painter.line_segment([xy(pair[0]),xy(pair[1])],(2.*radius*unit,c));}
            };
            for s in &self.current.strokes{draw(&s.points,s.radius,s.erase);}
            draw(&self.path,self.radius,self.mode==2);
            ui.horizontal(|ui|{
                apply=ui.add_enabled(self.path.is_empty(),egui::Button::new("本地重新合成")).clicked();
                if ui.button("放弃修改").clicked(){self.current=self.applied.clone();self.path.clear();}
            });
        }
        if self.mode==0{ui.weak("融合只调整半透明边缘。放大后拖动查看。");}
        else{ui.weak("右键拖动平移。补边会引入原蒙版外的回图，限于原裁块和限定框。");}
        apply
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::app_with_two_photos;
    #[test]
    fn style_and_prompt_follow_new_photos_but_not_other_providers_or_regions(){
        let mut app=app_with_two_photos();
        let mut desk=Desk::default();
        desk.choose_portrait(&app.photos[0],Portrait::Outfit,None);
        let image=exchange::Reference::open(&app.photos[0].path,ReferenceKind::Outfit).unwrap();
        let preview=Preview::new(lumacore::io::decode(image.bytes()).unwrap().img);
        desk.style=Some(Style{image:Arc::new(image),preview,prompt:"衣服".into()});
        desk.prompt="本组蓝西装".into();
        assert!(desk.can_continue_series());
        desk.next_in_series(&mut app);
        assert_eq!(app.current,1);
        assert!(desk.review.is_none() && !desk.busy());
        assert_eq!(desk.series_kind(),Some(ReferenceKind::Outfit));
        assert_eq!(desk.prompt,"本组蓝西装");
        assert_eq!(desk.photo,Some(app.photos[1].id));
        let mut layers=vec![];
        desk.guide.as_ref().unwrap().target(&app.photos[1],&mut layers).unwrap();
        assert!(layers[0].include_points.is_empty() && layers[0].strokes.is_empty());
        desk.provider=Provider::ChatGpt;
        assert_eq!(desk.series_kind(),None);
        desk.provider=Provider::GeminiApp;
        desk.choose_portrait(&app.photos[1],Portrait::Background,None);
        assert_ne!(desk.series_kind(),Some(desk.style.as_ref().unwrap().image.kind));
    }
}
