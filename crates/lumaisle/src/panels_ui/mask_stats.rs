use crate::{gui::App, preview::RenderSpec, runtime::ModelRegistry};
use eframe::egui;
use lumacore::local::{mask_stats, MaskStats};
use std::sync::mpsc::{self, Receiver, TryRecvError};

type Stamp = (RenderSpec, usize);
#[derive(Default)]
pub(crate) struct Meter {
    job: Option<(Stamp, Receiver<Result<MaskStats, String>>)>,
    shown: Option<(Stamp, Result<(MaskStats, egui::TextureHandle), String>)>,
    mode: usize,
}
impl App {
    pub(crate) fn mask_statistics(&mut self, ui: &mut egui::Ui, index: usize) {
        egui::CollapsingHeader::new("选区直方图与羽化预览").id_salt("local-hist").show(ui,|ui|{
            let Some(p)=self.photos.get(self.current)else{return;};
            let Some(layer)=p.params.local_layers.get(index)else{return;};
            let key=(p.current_spec(self.working_px),index);
            let meter=&mut self.mask_stats;
            if let Some((stamp,rx))=meter.job.take(){
                match rx.try_recv(){
                    Err(TryRecvError::Empty)=>{
                        meter.job=Some((stamp,rx));
                        ui.spinner();
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(90));
                        return;
                    }
                    Err(_)=>meter.shown=Some((stamp,Err("选区统计中断".into()))),
                    Ok(recv) if key==stamp=>{
                        meter.shown=Some((stamp,recv.map(|data|{
                            let image=egui::ColorImage::from_gray([data.width,data.height],&data.preview);
                            (data,ui.ctx().load_texture("opacity-mask",image,egui::TextureOptions::LINEAR))
                        })));
                    }
                    _=>{}
                }
            }
            if let Some((_,result))=meter.shown.as_ref().filter(|(stamp,_)|*stamp==key){
                let (stats,thumb)=match result{
                    Ok(pair)=>pair,
                    Err(e)=>{ui.weak(e);return;}
                };
                let scale=(ui.available_width()/thumb.size_vec2().x).min(119./thumb.size_vec2().y);
                ui.image((thumb.id(),thumb.size_vec2()*scale));
                ui.small(format!("覆盖 {:.1}%    半透明 {:.1}%",100.*stats.coverage,100.*stats.feather));
                ui.horizontal_wrapped(|ui|{
                    for(i,name)in["亮度","色相","饱和度","明度"].iter().enumerate(){
                        ui.selectable_value(&mut meter.mode,i,*name);
                    }
                });
                let (r,response)=ui.allocate_exact_size(egui::vec2(ui.available_width(),54.),egui::Sense::hover());
                let pen=ui.painter_at(r);
                let bins=&stats.histograms[meter.mode];
                let max=bins.iter().copied().fold(1f32,f32::max);
                for(i,n)in bins.iter().enumerate(){
                    let left=r.left()+r.width()*i as f32/64.;
                    let h=(*n/max).sqrt()*r.height();
                    let colour=if meter.mode==1{
                        let rgb=lumacore::color::hsv_to_rgb([i as f32*360./64.,0.72,0.93]).map(|c|(c*255.)as u8);
                        egui::Color32::from_rgb(rgb[0],rgb[1],rgb[2])
                    }else{crate::theme::current(ui.ctx()).text_secondary};
                    pen.rect_filled(egui::Rect::from_min_size(egui::pos2(left,r.bottom()-h),egui::vec2(r.width()/64.,h)),0.,colour);
                }
                response.on_hover_text("按局部调整前的像素和选区透明度统计。色相额外按饱和度加权，低饱和色贡献较小。");
            }else if let Some(input)=self.preview.range_input(key.0){
                let (tx,rx)=mpsc::channel();
                let model=ModelRegistry::global().bg_model.clone();
                let layer=layer.clone();
                let ctx=ui.ctx().clone();
                meter.job=Some((key,rx));
                std::thread::spawn(move||{
                    let _=tx.send(mask_stats(&input,&layer,model.as_deref().map(|p|p.as_path())));
                    ctx.request_repaint();
                });
                ui.spinner();
            }else{
                ui.weak("请等待当前预览完成后查看。");
            }
        });
    }
}
