//! Portrait guides live only in the subscription panel. They become a neutral
//! selection in the render job, never a grading layer in the open document.
use super::{App,Desk,Photo,Provider,Target};
use crate::theme;
use eframe::egui::{self,Color32,Pos2,Rect,Sense,Stroke,Vec2};
use lumacore::local::{BrushStroke,LocalLayer,Shape};

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
pub(crate) enum Portrait { Hair, Outfit, Passer, Occlusion, Background }

impl Portrait {
    pub(super) const ALL:[Self;5]=[Self::Hair,Self::Outfit,Self::Passer,Self::Occlusion,Self::Background];
    pub(super) const LABELS:[&'static str;5]=["补发","换装","去路人","去遮挡","重建背景"];
    pub(crate) fn hint(prompt:&str)->Option<(Self,&'static str)>{
        let groups=[
            (Self::Outfit,&["换装","换衣","换成西装","换件","换一套","穿上","更换服装","换套","换个衣服"][..]),
            (Self::Background,&["换背景","换个背景","替换背景","背景换成","更换背景","重建背景","换景"][..]),
            (Self::Passer,&["去路人","移除路人","消除路人","清除路人","去掉路人","消除杂物"][..]),
            (Self::Occlusion,&["去遮挡","去反光","镜片反光","去掉遮挡","移除遮挡","挡脸的头发"][..]),
            (Self::Hair,&["补发","补齐发","填补发","补刘海","换发型","加刘海","补头发"][..]),
        ];
        for (kind,words) in groups{
            if words.iter().any(|w|prompt.match_indices(w).any(|(i,_)|{
                !["不","别","无需","禁止","不要","不用","不必","不许"].iter().any(|prefix|prompt[..i].trim_end().ends_with(prefix))
            })){return Some((kind,Self::LABELS[kind as usize]));}
        }
        None
    }

    pub fn from_panel(panel:Option<&str>)->Option<Self>{
        let label=panel?.strip_prefix("人像修图-")?;
        Self::ALL.into_iter().find(|&i|Self::LABELS[i as usize]==label)
    }

    pub(super) fn styles(self)->&'static [(&'static str,&'static str)]{
        match self {
            Self::Hair=>&[
                ("发缝修补","只填补选区内过宽的发缝，顺着原有分缝和发丝方向自然增密，保留细碎绒毛、灰白发、反光与原发色。保持发际线、眉眼、肤色和脸型。"),
                ("发际线","只在标记处补上稀疏发际线，用短绒毛自然过渡，延续原有密度与发色。保留真实毛孔，不改变眉眼或额头轮廓。"),
                ("轻薄刘海","只在选区增加轻薄自然的刘海，发色、发丝走向和光泽与原发一致，露出部分额头，保持眉眼、脸型与表情。")],
            Self::Outfit=>&[
                ("海军蓝西装","将白色选区里的衣服替换为深海军蓝色单排扣西装和白衬衫，领口贴合脖颈，保留自然布料纹理、原始肩线、姿态和光照。不要改变面部、胡须、眼镜、发型、皮肤和背景。只输出一张写实人像照片。"),
                ("白衬衫","将选中的衣服换成剪裁自然的白色棉质衬衫，保留布料高光层次、肩线、手部遮挡及首饰。人物五官、头发、体态和背景保持原样。"),
                ("针织衫","只将选中衣物改成燕麦色细针羊毛衫，领缘自然贴合，保留身体轮廓、手臂、发丝、首饰、邻近人物和环境光。")],
            Self::Passer=>&[
                ("移除路人","仅移除选中人物和白色区域内属于此人的物品与影子。按周围的透视与光线续接地面和背景。保留其他人物、脸部、文字及建筑，不新增人物。"),
                ("清理杂物","移除标记的小物件，用相邻地面或墙面的纹理自然补齐。维持图案透视、景深、颗粒与光照，保留其他物件和所有人物。")],
            Self::Occlusion=>&[
                ("去挡脸发丝","只去除白色选区里挡脸的零散发丝，依据周围皮肤纹理、颜色和光线补齐。保留真实肤质、原有五官、表情和痣，不改变身份。"),
                ("去镜片反光","只减轻白色选区内的镜片反光，保留镜框和镜片边缘，不改变眼睛形状、瞳孔、视线、睫毛和表情。"),
                ("修小遮挡","只消除选区内的小块遮挡，按周围可见纹理补齐，保持原有身份特征和光影，不更换五官，不做整脸美化。")],
            Self::Background=>&[
                ("自然花园","将白色区域替换为柔和逆光下的自然花园，匹配人物受光方向、色温、景深和地面接触阴影。保留黑色区域内的人物、服饰、发丝边缘和手指间隙。"),
                ("影棚灰","把白色背景区重建为低对比的浅灰影棚渐变，保留真实接触阴影和原有光线方向，人物轮廓与发丝自然衔接。"),
                ("修复原景","清理白色背景区域的杂乱物件，沿周围景物还原自然纹理、透视和光照，保留当前地点感、人物与前景。")],
        }
    }
}

pub(super) struct Guide {
    pub kind:Portrait,
    source:(u64,u64),
    layer:LocalLayer,
    bounds:Option<[f32;4]>,
    marked:bool,
    single:bool,
    // Only the order is needed for undo. Positions live in the selection.
    marks:Vec<bool>,
    tool:usize,
    radius:f32,
    zoom:f32,
    center:Pos2,
    drag:Vec<[f32;2]>,
}

impl App {
    pub(crate) fn prepare_portrait_prompt(&mut self,kind:Portrait){
        if self.ai_running()||self.ai_pending.is_some()||self.layer_scope.is_some()||!self.subscription.available_for_trial(){return;}
        let Some(p)=self.photo()else{return;};
        let pose=p.active_face_idx.and_then(|n|p.detected_faces.get(n)).map(|f|f.bbox);
        self.portrait_edit(kind,pose);
        let desk=&mut self.subscription;
        desk.prompt=self.ai_prompt.trim().to_string();
        desk.info="已带入修图要求。请核对适用范围和附件，尚未发送。".into();
        self.show_ai_controls=false;
    }

    pub(crate) fn portrait_edit(&mut self,kind:Portrait,face:Option<[f32;4]>) {
        let mut desk=std::mem::take(&mut self.subscription);
        desk.open=true;
        if !desk.busy() {
            desk.page=0;
            desk.provider=Provider::GeminiApp;
            desk.review=None;
            if let Some(p)=self.photo() {
                desk.choose_portrait(p,kind,face);
                if kind==Portrait::Outfit && (p.detected_faces.len()>1 || p.liquify.faces.len()>1){
                    if let Some(ref mut guide)=desk.guide{guide.set_single(true);}
                    desk.info="合照请点选目标衣物并检查选区，尚未发送。".into();
                }
            }
            else {desk.photo=None;desk.guide=Some(Guide::empty(kind,(0,0)));}
        }
        self.subscription=desk;
    }
}

impl Desk {
    pub(super) fn choose_portrait(&mut self,p:&Photo,kind:Portrait,face:Option<[f32;4]>) {
        self.photo=Some(p.id);
        self.scope=3;
        self.guide=Some(Guide::new(p,kind,face));
        self.prompt=kind.styles()[0].1.into();
        self.confirm=false;
        self.info.clear();
        self.error=None;
    }
}

fn ordered(a:[f32;2],b:[f32;2])->Option<[f32;4]>{
    let [x,y]=a;
    let [u,v]=b;
    ((x-u).abs()>1. && (y-v).abs()>1.).then_some([x.min(u)/100.,y.min(v)/100.,x.max(u)/100.,y.max(v)/100.])
}

impl Guide {
    fn empty(kind:Portrait,source:(u64,u64))->Self {
        let (shape,invert,edge,radius)=match kind{
            Portrait::Hair=>(Shape::Brush,false,1.,1.2),
            Portrait::Outfit=>(Shape::Clothes,false,4.,2.),
            Portrait::Passer=>(Shape::Pedestrian,false,2.,2.5),
            Portrait::Occlusion=>(Shape::Brush,false,1.,0.8),
            Portrait::Background=>(Shape::Matte,true,2.,2.),
        };
        Self{kind,source,layer:LocalLayer{shape,invert,edge_feather:edge,protect_hands:kind==Portrait::Outfit && lumacore::hands::available(),..Default::default()},
            bounds:None,marked:false,single:false,marks:Vec::new(),tool:usize::from(shape==Shape::Brush),radius,
            zoom:1.,center:Pos2::new(0.5,0.5),drag:Vec::new()}
    }

    pub(super) fn new(p:&Photo,kind:Portrait,face:Option<[f32;4]>)->Self{
        let mut s=Self::empty(kind,(p.source_rev,p.crop_rev));
        if let Some([x,y,w,h])=face{
            let top=if kind==Portrait::Hair {y} else {y+h*0.5};
            s.center=Pos2::new(x+w*0.5,top);
            s.zoom=(0.62/h.max(w)).clamp(1.,6.);
        }
        s
    }
    pub(super) fn matches(&self,p:&Photo)->bool{self.source==(p.source_rev,p.crop_rev)}

    fn ready(&self)->bool{
        if self.single && self.layer.include_points.is_empty(){return false;}
        match self.layer.shape{
            Shape::Brush=>self.layer.strokes.iter().any(|s|!s.erase),
            Shape::Pedestrian=>self.marked,
            _=>true,
        }
    }

    fn set_single(&mut self,enabled:bool){
        self.single=enabled;
        if enabled{self.layer.jacket=false;}
        self.tool=if enabled {3}else{0};
        self.layer.include_points.clear();
        self.layer.exclude_points.clear();
        self.marks.clear();
        self.drag.clear();
    }

    fn mark(&mut self,point:[f32;2],exclude:bool){
        if exclude && self.layer.include_points.is_empty(){return;}
        self.marks.push(exclude);
        if exclude {self.layer.exclude_points.push(point);}
        else {self.layer.include_points.push(point);}
    }

    fn undo_point(&mut self) {
        if let Some(exclude)=self.marks.pop(){
            if exclude {self.layer.exclude_points.pop();}
            else {self.layer.include_points.pop();}
        }
        if self.layer.include_points.is_empty(){self.tool=3;}
    }
    pub(super) fn target(&self,p:&Photo,layers:&mut Vec<LocalLayer>)->Result<Target,&'static str>{
        if !self.matches(p) || !self.ready(){return Err("请先在当前照片上标记需要修复的位置");}
        let index=layers.len();
        layers.push(self.layer.clone());
        Ok(if let Some(rect)=self.bounds{Target::Bounded(index,rect)}else{Target::Selection(index)})
    }

    fn reset(&mut self,manual:bool){
        let (center,zoom)=(self.center,self.zoom);
        *self=Self::empty(self.kind,self.source);
        self.center=center;
        self.zoom=zoom;
        if manual {self.layer.shape=Shape::Brush;self.layer.invert=false;self.tool=1;}
    }

    pub(super) fn draw(&mut self,ui:&mut egui::Ui,p:&Photo,working:u32)->bool{
        let Some(texture)=p.texture.as_ref().filter(|_|p.rendered_spec==Some(p.current_spec(working))) else {
            ui.weak("等待当前构图和修图预览完成…");
            return false;
        };
        let brush=self.layer.shape==Shape::Brush;
        if matches!(self.layer.shape,Shape::Clothes|Shape::Matte){
            let clothing=self.kind==Portrait::Outfit;
            if clothing && !self.single && self.layer.shape==Shape::Clothes {
                ui.checkbox(&mut self.layer.jacket,"扩到肩袖 · 仅单人照").on_hover_text("需要增加外套、衣领或袖子时启用。会扩大生成范围，请在发送前查看蒙版。");
            }
            if clothing && (lumacore::hands::available() || self.layer.protect_hands){
                ui.checkbox(&mut self.layer.protect_hands,"保护手指与手掌").on_hover_text("只在本机定位。密集遮挡或未识别时，请在提交前放大核对蒙版。");
            }
            ui.horizontal_wrapped(|ui|{
                if ui.selectable_label(!self.single,if clothing{"全部衣物"}else{"保留全部人物"}).clicked() && self.single {
                    self.set_single(false);
                }
                if ui.selectable_label(self.single,if clothing{"单人换装"}else{"只留一人"}).clicked() && !self.single {
                    self.set_single(true);
                }
                if self.single {
                    ui.selectable_value(&mut self.tool,3,format!("目标点 {}",self.layer.include_points.len()));
                    ui.add_enabled_ui(!self.layer.include_points.is_empty(),|ui|{
                        ui.selectable_value(&mut self.tool,4,format!("排除点 {}",self.layer.exclude_points.len()));
                        if ui.small_button("撤一点").clicked(){self.undo_point();}
                    });
                }
            });
            if self.single && !clothing {
                ui.colored_label(theme::current(ui.ctx()).status_warn,"只保留绿点人物，其他人可能随背景一起替换。");
            }
        }
        ui.horizontal_wrapped(|ui|{
            if !brush {
                let name=if self.kind==Portrait::Passer {"点选人物"}else{"限定范围"};
                ui.selectable_value(&mut self.tool,0,name);
            }
            ui.selectable_value(&mut self.tool,1,if brush{"涂抹"}else{"加选"});
            ui.selectable_value(&mut self.tool,2,"保护");
            if ui.add_enabled(!self.layer.strokes.is_empty(),egui::Button::new("撤一笔")).clicked(){self.layer.strokes.pop();}
            if ui.small_button("重置").clicked(){self.reset(false);}
            if !brush && ui.small_button("改手绘").clicked(){self.reset(true);}
        });
        let hint=match (self.tool,self.kind){
            (3,Portrait::Outfit)=>"点击目标衣服内部。袖子不相连时可补点，再给旁人的衣服加排除点。",
            (3,_)=>"点击要保留的人物身体。相连时在旁人身上添加排除点。",
            (4,Portrait::Outfit)=>"橙点标记不换装的衣服。贴近交界处时可多次点选。",
            (4,_)=>"橙点标记要随背景替换的人物。想保留所有人请切回默认模式。",
            (0,Portrait::Passer)=>"点在路人衣服内部。相连人物无法分开时改用手绘。",
            (0,Portrait::Outfit)=>"拖框限定换装范围，框外保持原样。合照可选单人换装。",
            (0,Portrait::Background)=>"拖框可只重建一部分背景，框外保持原样。",
            (2,_)=>"蓝色笔触用于保护细节。发送前以最终蒙版为准。",
            (_,Portrait::Hair)=>"轻涂发缝或缺发处。尽量避开额头、眉眼和发饰。",
            (_,Portrait::Occlusion)=>"放大后只涂小遮挡。遮住的细节将由模型推测。",
            _=>"红色笔触扩大选区。发送前以最终蒙版为准。"
        };
        ui.weak(hint);
        ui.horizontal_wrapped(|ui|{
            if matches!(self.tool,1|2){
                ui.label("笔刷");
                ui.add(egui::DragValue::new(&mut self.radius).speed(0.1).range(0.2..=15.).suffix("%"));
            }
            if ui.small_button("−").clicked(){self.zoom=(self.zoom/1.5).max(1.);}
            ui.label(format!("{:.0}%",self.zoom*100.));
            if ui.small_button("＋").clicked(){self.zoom=(self.zoom*1.5).min(8.);}
            if ui.small_button("全图").clicked(){self.zoom=1.;}
            if self.bounds.is_some() && ui.small_button("取消框选").clicked(){self.bounds=None;}
            if self.layer.shape!=Shape::Brush {
                ui.label("边缘");
                ui.add(egui::DragValue::new(&mut self.layer.edge_shift).speed(0.3).range(-30.0..=30.0).suffix(" px"))
                    .on_hover_text("正值扩张，负值收缩，按长边 3000 像素折算。");
            }
        });
        let max=Vec2::new(ui.available_width(),(ui.ctx().screen_rect().height()*0.29).clamp(144.,260.));
        let (viewport,_)=ui.allocate_exact_size(max,Sense::hover());
        let size=texture.size_vec2();
        let fit=(max.x/size.x).min(max.y/size.y);
        let size=size*fit*self.zoom;
        let min=viewport.center()-size*self.center.to_vec2();
        let origin=|x:f32,mid:f32,extent:f32,avail:f32|{
            if extent<=avail {mid-extent*0.5}else{x.clamp(mid+avail*0.5-extent,mid-avail*0.5)}
        };
        let rect=Rect::from_min_size(Pos2::new(origin(min.x,viewport.center().x,size.x,max.x),
            origin(min.y,viewport.center().y,size.y,max.y)),size);
        let area=rect.intersect(viewport);
        let response=ui.interact(area,ui.id().with("portrait-mask"),Sense::click_and_drag());
        let painter=ui.painter().with_clip_rect(viewport.intersect(ui.clip_rect()));
        painter.rect_filled(viewport,theme::RADIUS,Color32::from_gray(23));
        painter.image(texture.id(),rect,Rect::from_min_max(Pos2::ZERO,Pos2::new(1.,1.)),Color32::WHITE);
        let uv=|pt:Pos2|{let v=((pt-rect.min)/size)*100.;[v.x.clamp(0.,100.),v.y.clamp(0.,100.)]};
        let xy=|[x,y]:[f32;2]|rect.min+size*Vec2::new(x,y)*0.01;
        let unit=size.x.min(size.y)*0.01;
        if response.dragged_by(egui::PointerButton::Secondary){
            let pan=response.drag_delta()/size;
            self.center=((viewport.center()-rect.min)/size-pan).clamp(Vec2::ZERO,Vec2::splat(1.)).to_pos2();
        }
        let primary=egui::PointerButton::Primary;
        let end=response.drag_stopped_by(primary)||response.clicked_by(primary);
        if response.drag_started_by(primary)||response.clicked_by(primary){
            self.drag.clear();
            if let Some(o)=ui.input(|i|i.pointer.press_origin()).filter(|o|area.contains(*o)){self.drag.push(uv(o));}
        }
        if let Some(pos)=response.interact_pointer_pos().filter(|_|end||response.dragged_by(primary)){
            let pt=uv(area.clamp(pos));
            if self.drag.last().is_none_or(|last|xy(*last).distance(xy(pt))>0.6){self.drag.push(pt);}
            if end{
                if self.tool>=3 {
                    self.mark(pt,self.tool==4);
                }else if self.tool!=0{
                    self.layer.strokes.push(BrushStroke{radius:self.radius,feather:35.,erase:self.tool==2,
                        points:std::mem::take(&mut self.drag)});
                }else if self.kind==Portrait::Passer{
                    [self.layer.x,self.layer.y]=pt;
                    self.marked=true;
                    self.layer.strokes.clear();
                }else if let Some(b)=ordered(self.drag[0],pt){self.bounds=Some(b);}
                self.drag.clear();
            }
        }
        if !end && !ui.input(|i|i.pointer.primary_down()){self.drag.clear();}
        let painter=painter.with_clip_rect(area.intersect(ui.clip_rect()));
        let stroke=|points:&[[f32;2]],radius:f32,erase:bool|{
            if let Some(&first)=points.first(){
                let color=if erase{Color32::from_rgba_unmultiplied(43,148,255,148)}else{Color32::from_rgba_unmultiplied(255,62,85,138)};
                painter.circle_filled(xy(first),radius*unit,color);
                for pair in points.windows(2){painter.line_segment([xy(pair[0]),xy(pair[1])],Stroke::new(radius*unit*2.,color));}
            }
        };
        for s in &self.layer.strokes{stroke(&s.points,s.radius,s.erase);}
        if matches!(self.tool,1|2) {stroke(&self.drag,self.radius,self.tool==2);}
        for (points,color) in [
            (&self.layer.include_points,Color32::from_rgb(16,172,96)),
            (&self.layer.exclude_points,Color32::from_rgb(238,112,36)),
        ] {
            for &point in points {
                let pos=xy(point);
                painter.circle_filled(pos,5.5,color);
                painter.circle_stroke(pos,5.5,(1.3,Color32::WHITE));
            }
        }
        let draw_rect=|a,b|painter.rect_stroke(Rect::from_two_pos(a,b),2.,(1.7,Color32::LIGHT_BLUE),egui::StrokeKind::Inside);
        if let Some([l,t,r,b])=self.bounds{draw_rect(xy([l*100.,t*100.]),xy([r*100.,b*100.]));}
        if self.marked {
            let point=xy([self.layer.x,self.layer.y]);
            painter.circle_filled(point,6.,Color32::from_rgb(245,65,72));
            painter.circle_stroke(point,6.,(1.5,Color32::WHITE));
        }
        if self.tool==0 && self.kind!=Portrait::Passer && self.drag.len()>1 {
            draw_rect(xy(self.drag[0]),xy(*self.drag.last().unwrap()));
        }
        if let Some(hover)=response.hover_pos(){
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            if matches!(self.tool,1|2) {painter.circle_stroke(hover,self.radius*unit,(1.,Color32::WHITE));}
        }
        ui.small("右键拖动平移 · 白色蒙版为最终修改区");
        self.ready() && self.drag.is_empty()
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::gui::tests::app_with_two_photos;

    #[test]
    fn subject_isolation_is_explicit_and_undo_never_selects_everyone(){
        let app=app_with_two_photos();
        let photo=&app.photos[0];
        for kind in [Portrait::Outfit,Portrait::Background] {
            let mut g=Guide::new(photo,kind,None);
            assert!(g.ready() && !g.single);
            assert_eq!(g.layer.invert,kind==Portrait::Background);
            g.set_single(true);
            assert!(!g.ready());
            g.mark([25.,50.],false);
            g.mark([75.,55.],true);
            g.mark([30.,70.],false);
            g.undo_point();
            let mut layers=Vec::new();
            g.target(photo,&mut layers).unwrap();
            assert_eq!(layers[0].include_points,[[25.,50.]]);
            assert_eq!(layers[0].exclude_points,[[75.,55.]]);
            g.undo_point();
            g.undo_point();
            assert!(!g.ready() && g.single);
            g.set_single(false);
            assert!(g.ready() && g.layer.include_points.is_empty() && g.layer.exclude_points.is_empty());
        }
    }

    #[test]
    fn portrait_tools_keep_the_edit_recipe_untouched_and_reject_stale_geometry(){
        let mut app=app_with_two_photos();
        let initial=app.photos[0].params.clone();
        for kind in Portrait::ALL {
            app.portrait_edit(kind,None);
            let desk=&app.subscription;
            assert_eq!(desk.scope,3);
            assert_eq!(desk.provider,Provider::GeminiApp);
            assert!(!desk.prompt.is_empty() && !desk.busy());
            let g=desk.guide.as_ref().unwrap();
            let mut layers=Vec::new();
            let t=g.target(&app.photos[0],&mut layers);
            let automatic=matches!(kind,Portrait::Outfit|Portrait::Background);
            assert_eq!(t.is_ok(),automatic);
            assert_eq!(layers.len(),usize::from(automatic));
            assert_eq!(initial,app.photos[0].params);
        }
        app.photos[0].mark_crop_dirty();
        assert!(app.subscription.guide.as_ref().unwrap().target(&app.photos[0],&mut vec![]).is_err());
    }

    #[test]
    fn a_group_box_limits_clothing_and_manual_marks_are_required(){
        let app=app_with_two_photos();
        let p=&app.photos[0];
        let mut guide=Guide::new(p,Portrait::Outfit,None);
        guide.bounds=ordered([80.,95.],[45.,25.]);
        let mut layers=vec![LocalLayer::default()];
        let Target::Bounded(1,bounds)=guide.target(p,&mut layers).unwrap() else{panic!()};
        assert_eq!(bounds,[0.45,0.25,0.8,0.95]);
        assert_eq!(layers[1].shape,Shape::Clothes);
        assert!(ordered([1.,2.],[1.,90.]).is_none());
        guide.reset(true);
        assert!(!guide.ready() && guide.bounds.is_none());
        let mut mask=BrushStroke{radius:0.8,feather:35.,erase:true,points:vec![[10.,12.]]};
        guide.layer.strokes.push(mask.clone());
        assert!(!guide.ready());
        mask.erase=false;
        guide.layer.strokes.push(mask);
        assert!(guide.ready());
        let mut person=Guide::new(p,Portrait::Passer,None);
        assert!(!person.ready());
        person.marked=true;
        assert!(person.ready());
        person.reset(true);
        assert!(!person.marked && !person.ready());
    }
}

#[test]
fn generation_hint_is_advisory_and_does_not_invert_negative_requests(){
    assert_eq!(Portrait::hint("请换装为深蓝正装").map(|v|v.0),Some(Portrait::Outfit));
    assert_eq!(Portrait::hint("只想调亮，不要换背景"),None);
    assert_eq!(Portrait::hint("别换装，去掉路人").map(|v|v.0),Some(Portrait::Passer));
    assert_eq!(Portrait::hint("保留现有发型，减淡额纹"),None);
}
