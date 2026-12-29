//! Exact OIDN tile comparison. Only two small sRGB crops survive the task.
use crate::{
    gui::App,
    preview::{PreviewFrame, RenderSpec},
};
use eframe::egui;
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Clone, Copy, PartialEq)]
struct Key {
    spec: RenderSpec,
    long_edge: Option<u32>,
    center: [f32; 2],
    amount: u8,
    protect: bool,
    edge: usize,
}
struct Job {
    key: Key,
    rx: Receiver<Result<[PreviewFrame; 2], String>>,
}
#[derive(Default)]
pub(crate) struct Review {
    job: Option<Job>,
    pair: Option<(Key, [egui::TextureHandle; 2])>,
    center: Option<[f32; 2]>,
    error: String,
}
impl App {
    pub(crate) fn noise_comparison(&mut self, ui: &mut egui::Ui) {
        let Some(photo) = self.photo() else {
            return;
        };
        let spec = photo.current_spec(self.working_px);
        let thumb = photo.texture.as_ref().map(|t| (t.id(), t.size_vec2()));
        let pending = photo.raw_pending() || photo.rendered_spec.is_none();
        let hint = photo.shooting().denoise_hint(photo.raw.exposure_ev);
        ui.horizontal_wrapped(|ui| {
            if let Some(n) = hint {
                if ui
                    .small_button(format!("按 ISO 建议 {n}"))
                    .on_hover_text("根据感光度、快门和 RAW 曝光估算，请留意已有的 RAW 降噪。")
                    .clicked()
                {
                    self.ai_denoise = n;
                }
            }
            if self.ai_denoise > 0 {
                ui.checkbox(&mut self.portrait_protect, "人像细节保护")
                    .on_hover_text("对头发、眉眼和皮肤降低降噪强度。需要人像分区和面部模型。");
            }
        });
        if self.ai_denoise == 0 {
            return;
        }
        ui.collapsing("100% 降噪对照",|ui|{
            let view=&mut self.noise_proof;
            let ctr=view.center.get_or_insert([0.5;2]);
            if let Some((id,dims))=thumb{
                let scale=(ui.available_width()/dims.x).min(144./dims.y);
                let (r,resp)=ui.allocate_exact_size(dims*scale,egui::Sense::click_and_drag());
                if let Some(p)=resp.interact_pointer_pos().filter(|_|resp.clicked()||resp.dragged()){
                    let uv=(p-r.min)/r.size();
                    *ctr=[uv.x.clamp(0.,1.),uv.y.clamp(0.,1.)];
                }
                let pen=ui.painter_at(r);
                pen.image(id,r,egui::Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.,1.)),egui::Color32::WHITE);
                pen.circle_stroke(r.min+r.size()*egui::vec2(ctr[0],ctr[1]),6.,(1.6,egui::Color32::WHITE));
            }
            let ppp=ui.ctx().pixels_per_point();
            let edge=(((ui.available_width()-ui.spacing().item_spacing.x)*0.5*ppp).floor() as usize).clamp(48,480);
            let key=Key{spec,long_edge:self.long_edge,center:*ctr,amount:self.ai_denoise,protect:self.portrait_protect,edge};
            if let Some(job)=view.job.take(){
                match job.rx.try_recv(){
                    Err(TryRecvError::Empty)=>{
                        ui.spinner();
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
                        view.job=Some(job);
                    }
                    Err(_)=>view.error="对照生成中断".into(),
                    Ok(Ok(pair))=>view.pair=Some((job.key,pair.map(|p|ui.ctx().load_texture("noise-patch",p.into_color_image(),egui::TextureOptions::NEAREST)))),
                    Ok(Err(e))=>view.error=e,
                }
            }
            ui.small("点击缩略图选位置。左侧为降噪前，右侧为降噪后，各显示一个输出像素对应一个屏幕像素。");
            if let Some((_,textures))=view.pair.as_ref().filter(|(stamp,_)|stamp==&key){
                ui.horizontal(|ui|{
                    for tex in textures{ui.image((tex.id(),tex.size_vec2()/ppp));}
                });
            }
            if !view.error.is_empty(){ui.colored_label(crate::theme::STATUS_ERR,&view.error);}
            let start=ui.add_enabled(!pending&&view.job.is_none(),egui::Button::new("计算当前区域")).on_hover_text("包含当前编辑和输出尺寸。此处单独比较 RGB 降噪，不含后续超分、输出锐化或水印。").clicked();
            if start{
                let Some(task)=self.export_job(self.current,"proof.png".into())else{return;};
                let (tx,rx)=mpsc::channel();
                self.noise_proof.error.clear();
                self.noise_proof.job=Some(Job{key,rx});
                let ctx=ui.ctx().clone();
                std::thread::spawn(move||{
                    let run=||{
                        let source=match task.cached_source{
                            Some(s)=>s,
                            None=>std::sync::Arc::new(lumacore::io::load_edit(&task.source_path,&task.options.raw)?),
                        };
                        let (a,b)=lumacore::batch::denoise_comparison(&source,&task.options,key.center,key.edge)?;
                        let space=task.options.raw.working_space;
                        Ok([PreviewFrame::from_working(&a,space)?,PreviewFrame::from_working(&b,space)?])
                    };
                    let _=tx.send(run());
                    ctx.request_repaint();
                });
            }
        });
    }
}
