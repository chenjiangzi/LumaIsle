use eframe::egui;
use lumacore::layers::{Blend, ImageLayer};
use crate::{gui::App,widgets::{self,TrackStyle}};

impl App {
    pub(super) fn image_layers(&mut self,ui:&mut egui::Ui,query:&str) {
        if !["图片图层","混合模式","叠加","透明度","滤色","正片叠底","psd","layer"].iter().any(|v|v.contains(query)) {return;}
        let count=self.photo().map_or(0,|p|p.params.image_layers.len());
        let focus=self.focus_group==Some(23);
        let (body,clear,header)=widgets::section_header_with_reset(ui,"image_layers","图片图层",None,count,count>0,focus || !query.is_empty(),|ui|self.layer_controls(ui));
        if body.is_none() || clear { self.moving_layer=None; }
        if focus {header.scroll_to_me(Some(egui::Align::TOP));}
        if clear {self.edit_current("清空图片图层",false,|p|p.params.image_layers.clear());}
    }

    fn layer_controls(&mut self,ui:&mut egui::Ui){
        let importing=self.psd_import.is_some();
        if ui.add_enabled(!importing,egui::Button::new(if importing {"正在提取图层…"}else{"从 PSD / PSB 提取图层…"}))
            .on_hover_text("支持普通 RGB 像素图层和不透明底图，在新目录保存工程。复杂文档可直接打开合并图。").clicked(){
            if let Some(path)=rfd::FileDialog::new().add_filter("分层文档",&["psd","psb"]).pick_file() {
                if let Some(parent)=rfd::FileDialog::new().set_title("选择工程保存目录，将新建独立子文件夹").pick_folder(){
                    let stem=path.file_stem().unwrap_or_default().to_string_lossy();
                    let mut folder=parent.join(format!("{stem} - 光屿图层"));
                    let mut i=2;
                    while folder.exists(){folder=parent.join(format!("{stem} - 光屿图层 ({i})"));i+=1;}
                    let (tx,rx)=std::sync::mpsc::channel();
                    self.psd_import=Some(rx);
                    std::thread::spawn(move||{let _=tx.send(lumacore::psd_import::extract_project(&path,&folder));});
                    ui.ctx().request_repaint();
                }
            }
        }
        let Some(photo)=self.photos.get(self.current) else {ui.weak("导入底图后添加图层");return;};
        let id=egui::Id::new(("picture-layers",photo.id.0));
        let layers=&photo.params.image_layers;
        if ui.add_sized([ui.available_width(),crate::theme::CONTROL_H],egui::Button::new("添加图片图层…")).clicked(){
            if let Some(path)=rfd::FileDialog::new().add_filter("图片", &["jpg","jpeg","png","webp","tif","tiff","bmp"]).pick_file(){
                let index=layers.len();
                self.edit_current("添加图片图层",false,|p|p.params.image_layers.push(ImageLayer{path,..Default::default()}));
                ui.ctx().data_mut(|d|d.insert_temp(id,index));
            }
            return;
        }
        if layers.is_empty(){ui.weak("支持透明 PNG、混合模式和分层 PSD 导出");return;}
        if ui.small_button("重新载入素材").on_hover_text("替换外部文件后点此刷新预览").clicked() {
            let photo=&mut self.photos[self.current];
            photo.source_rev+=1;
            photo.mark_recipe_dirty();
            return;
        }
        let mut index=ui.ctx().data(|d|d.get_temp::<usize>(id)).unwrap_or(layers.len()-1).min(layers.len()-1);
        let prior=index;
        for (i,layer) in layers.iter().enumerate().rev() {
            let name=layer.path.file_name().unwrap_or_default().to_string_lossy();
            let label=format!("{}  {}{}",i+1,if layer.enabled{""}else{"已隐藏 · "},name);
            let button=egui::Button::new(label).truncate().selected(i==index);
            if ui.add_sized([ui.available_width(),crate::theme::CONTROL_H],button).on_hover_text(layer.path.display().to_string()).clicked(){
                index=i;
            }
        }
        ui.ctx().data_mut(|d|d.insert_temp(id,index));
        let mut next=layers[index].clone();
        let target=(photo.id,index);
        if ui.add_enabled(next.enabled && next.opacity>0. && !self.ai_running() && self.ai_pending.is_none(),
            egui::Button::new("AI 只精调此图层…")).on_hover_text("不会改动底图，不自动发送图片").clicked(){
            self.open_layer_assistant(index+1);
            return;
        }
        if prior!=index {self.moving_layer=None;}
        let moving=self.moving_layer==Some(target);
        if ui.add_enabled(next.enabled,egui::Button::new(if moving {"完成移动"} else {"在画布移动图层"}).selected(moving)).clicked() {
            self.clear_local_canvas(ui.ctx());
            self.show_original=false;
            self.split_ab=false;
            self.brush_mode=false;
            self.moving_layer=(!moving).then_some(target);
            return;
        }
        let mut remove=false;
        let mut shift=0;
        ui.horizontal(|ui| {
            ui.checkbox(&mut next.enabled,"显示");
            if ui.add_enabled(index+1<layers.len(),egui::Button::new("上移")).clicked(){shift=1;}
            if ui.add_enabled(index>0,egui::Button::new("下移")).clicked(){shift=-1;}
            remove=ui.button("删除").clicked();
        });
        if remove {
            self.moving_layer=None;
            self.edit_current("删除图片图层",false,|p|{p.params.image_layers.remove(index);});
            return;
        }
        if shift!=0 {
            self.moving_layer=None;
            let to=(index as isize+shift) as usize;
            self.edit_current("调整图层顺序",false,|p|p.params.image_layers.swap(index,to));
            ui.ctx().data_mut(|d|d.insert_temp(id,to));
            return;
        }
        let mut changed=false;
        let mut start=false;
        let mut stop=false;
        let mut discrete=false;
        ui.horizontal(|ui|{
            ui.label("混合模式");
            egui::ComboBox::from_id_salt(id.with("blend")).selected_text(next.blend.label()).show_ui(ui,|ui|{
                for mode in Blend::ALL {ui.selectable_value(&mut next.blend,mode,mode.label());}
            });
            if ui.button("居中").clicked(){next.x=50.;next.y=50.;}
        });
        if next!=layers[index]{changed=true;discrete=true;}
        ui.push_id(id.with(index),|ui|{
            for (key,label,field,min,max,default) in [
                ("opacity","不透明度",&mut next.opacity,0.,100.,100.),
                ("scale","缩放",&mut next.scale,1.,300.,60.),
                ("x","水平位置",&mut next.x,0.,100.,50.),
                ("y","垂直位置",&mut next.y,0.,100.,50.),
            ]{
                let s=widgets::precision_slider(ui,key,label,None,None,field,min,max,default,TrackStyle::Standard);
                start|=s.drag_started;stop|=s.drag_stopped;changed|=s.changed;discrete|=s.discrete_change;
            }
        });
        egui::CollapsingHeader::new("图层精调").id_salt(id.with(("grade",index))).default_open(true).show(ui,|ui|{
            ui.horizontal_wrapped(|ui|{
                ui.small("仅影响当前图层的可见像素");
                if ui.add_enabled(!next.grade.neutral(),egui::Button::new("复位精调").small()).clicked(){
                    next.grade=Default::default();changed=true;discrete=true;
                }
            });
            let g=&mut next.grade;
            for (key,label,field)in [
                ("grade_exposure","曝光",&mut g.exposure),("grade_contrast","对比度",&mut g.contrast),
                ("grade_warmth","色温",&mut g.temperature),("grade_tint","色调",&mut g.tint),
                ("grade_saturation","饱和度",&mut g.saturation)] {
                let s=widgets::precision_slider(ui,key,label,None,None,field,-100.,100.,0.,TrackStyle::Standard);
                start|=s.drag_started;stop|=s.drag_stopped;changed|=s.changed;discrete|=s.discrete_change;
            }
        });
        ui.weak("工程引用原文件，移动工程时请保留素材路径");
        let photo=&mut self.photos[self.current];
        if start {photo.history.begin_drag(photo.snapshot("调整图片图层"));}
        if changed {
            if discrete {photo.history.push(photo.snapshot("调整图片图层"));}
            photo.params.image_layers[index]=next;
            photo.mark_recipe_dirty();
            self.last_edit_at=Some(std::time::Instant::now());
            self.autosave_dirty_at=self.last_edit_at;
        }
        if stop {photo.history.end_drag(&photo.snapshot("调整图片图层"));}
    }

    pub(crate) fn move_image_layer(&mut self,response:&egui::Response,painter:&egui::Painter,rect:egui::Rect,index:usize) {
        let photo=&mut self.photos[self.current];
        let button=egui::PointerButton::Primary;
        if response.hovered() {response.ctx.set_cursor_icon(egui::CursorIcon::Move);}
        if response.drag_started_by(button){photo.history.begin_drag(photo.snapshot("移动图片图层"));}
        if response.dragged_by(button) {
            let delta=response.drag_delta()/rect.size()*100.;
            let layer=&mut photo.params.image_layers[index];
            layer.x=(layer.x+delta.x).clamp(0.,100.);
            layer.y=(layer.y+delta.y).clamp(0.,100.);
            photo.mark_recipe_dirty();
            self.last_edit_at=Some(std::time::Instant::now());
            self.autosave_dirty_at=self.last_edit_at;
        }
        if response.drag_stopped_by(button){photo.history.end_drag(&photo.snapshot("移动图片图层"));}
        let layer=&photo.params.image_layers[index];
        let centre=rect.min+rect.size()*egui::vec2(layer.x,layer.y)*0.01;
        painter.circle_stroke(centre,7.,(3.0_f32,egui::Color32::BLACK));
        painter.circle_stroke(centre,7.,(1.5_f32,egui::Color32::WHITE));
    }
}
