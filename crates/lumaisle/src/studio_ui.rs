//! One-shot creative edits run outside the preview queue. The user explicitly
//! saves a new PNG, which is imported as a new photograph on completion.
use std::{sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use eframe::egui;
use lumacore::studio::{Request,Target};
use crate::{gui::{App,RailTab},theme};
use lumacore::local::{Shape,LocalLayer};

pub(crate) const BANGS: &str="portrait photograph, (full straight blunt black bangs:1.5), dark fringe covering the forehead down to eyebrows, silky hair strands, natural lighting, realistic";
pub(crate) const RESTORE: &str="portrait photograph, rich dark natural hair, thick strands, matching hairstyle and lighting";
pub(crate) const SUIT: &str="tailored dark navy suit jacket, fine woven fabric, professional portrait photograph";

// Editable estimates only. The user can check and correct this region
// before starting a generation job.
fn hair_region([x,y,w,h]:[f32;4],bangs:bool)->LocalLayer {
    let low=if bangs {0.26} else {0.04};
    let points=[
        (-0.12,0.08),(-0.04,-0.24),(0.22,-0.40),(0.65,-0.42),(0.97,-0.26),
        (1.09,0.06),(0.98,low),(0.73,low-0.015),(0.49,low+0.015),(0.19,low),
        (0.,low+0.04)
    ];
    let outline=points.into_iter().map(|(u,v): (f32,f32)|
        [((x+w*u)*100.).clamp(0.,100.),((y+h*v)*100.).clamp(0.,100.)]).collect();
    LocalLayer{shape:Shape::Lasso,outline,edge_feather:7.,..Default::default()}
}

struct Pending {
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<Result<lumacore::studio::Generation,String>>,
    target:Option<crate::subscription::Stamp>,
    started: Instant,
    thread: std::thread::JoinHandle<()>,
}

pub(crate) struct Studio {
    prompt: String,
    seed: u32,
    steps: u8,
    fast: bool,
    legacy_noise:bool,
    as_layer:bool,
    open: bool,
    margins: [u8;4],
    pending: Option<Pending>,
}

impl Default for Studio {
    fn default() -> Self {
        Self { prompt:String::new(), seed:42, steps:16, fast:false, legacy_noise:false, as_layer:false, open:false, margins:[15,0,15,0], pending:None }
    }
}

impl Studio {
    pub fn stop(&mut self) {
        if let Some(job) = self.pending.take() {
            job.cancel.store(true,Ordering::Relaxed);
            let _=job.thread.join();
        }
    }
}

impl App {
    pub(crate) fn hair_studio(&mut self,ctx:&egui::Context,bbox:[f32;4],bangs:bool) {
        self.studio_selection(ctx,hair_region(bbox,bangs),if bangs {BANGS}else{RESTORE});
    }

    pub(crate) fn studio_selection(&mut self,ctx:&egui::Context,layer:LocalLayer,prompt:&str) {
        let Some(photo)=self.photo() else {return};
        let index=photo.params.local_layers.len();
        let selection=egui::Id::new(("local-selection",photo.id.0));
        self.clear_local_canvas(ctx);
        self.set_rail_tab(RailTab::Color);
        self.edit_current("创建生成选区",false,|p|p.params.local_layers.push(layer));
        ctx.data_mut(|d|d.insert_temp(selection,index));
        self.studio.prompt=prompt.to_owned();
        self.studio.open=true;
        self.panel_query.clear();
        self.focus_group=Some(lumacore::groups::LOCAL_ADJUSTMENTS);
        self.focus_frames=1;
        self.status="请先按住查看选区，确认没有覆盖眉眼或其他人物，再生成新图".into();
    }
    pub(crate) fn poll_studio(&mut self, ctx:&egui::Context) {
        let Some(job)=&self.studio.pending else {return};
        match job.result.try_recv() {
            Ok(Ok(output))=>{
                let target=job.target;
                if let Some(warning)=output.warning {
                    self.note(format!("{warning} 未自动回贴。{}",output.merged.display()));
                    self.loader.submit(vec![output.merged]);
                }else if let (Some(stamp),Some(layer))=(target,output.layer){
                    if crate::subscription::attach_layer(self,stamp,layer) {
                        self.clear_local_canvas(ctx);
                        self.set_rail_tab(RailTab::Color);
                        self.panel_query.clear();
                        self.focus_group=Some(23);
                        self.focus_frames=6;
                        self.show_original=false;
                        self.split_ab=false;
                        if let Some(p)=self.photo(){
                            ctx.data_mut(|d|d.insert_temp(egui::Id::new(("picture-layers",p.id.0)),p.params.image_layers.len()-1));
                        }
                        self.note(format!("本机生成已回贴。请保留图层及成片 {}",output.merged.display()));
                    }else{self.note(format!("原照片已变化，未自动回贴。成片在 {}",output.merged.display()));}
                }else{
                    self.note(format!("生成结果已另存为 {}",output.merged.display()));
                    self.loader.submit(vec![output.merged]);
                }
            },
            Ok(Err(e))=>self.note(e),
            Err(mpsc::TryRecvError::Disconnected)=>self.note("生成线程意外退出".into()),
            Err(mpsc::TryRecvError::Empty)=>{
                ctx.request_repaint_after(Duration::from_millis(250));
                return;
            }
        }
        self.studio.pending=None;
    }

    pub(crate) fn studio_controls(&mut self,ui:&mut egui::Ui,index:Option<usize>) {
        let title=if index.is_some() {"创成式填充 · 订阅与本地"} else {"扩图 · 订阅与本地"};
        let focus=index.is_some() && self.studio.open;
        if focus {self.studio.open=false;}
        let response=egui::CollapsingHeader::new(title).open(focus.then_some(true)).show(ui,|ui| {
            if let Some(job)=&self.studio.pending {
                ui.horizontal(|ui|{
                    ui.spinner();
                    ui.label(format!("本地生成中  {} 秒",job.started.elapsed().as_secs()));
                    if ui.button("取消").clicked() {job.cancel.store(true,Ordering::Relaxed);}
                });
                return;
            }
            let target=if let Some(i)=index {
                ui.weak("使用当前蒙版，仅改选中区域。先按住查看选区核对范围。");
                Target::Selection(i)
            } else {
                ui.weak("按工作图宽高向四周扩展，原画面保留。");
                egui::Grid::new("outpaint-margins").num_columns(4).show(ui,|ui| {
                    for (i,name) in ["左","上","右","下"].iter().enumerate() {
                        ui.label(*name);
                        ui.add(egui::DragValue::new(&mut self.studio.margins[i]).range(0..=60).suffix("%"));
                        if i%2==1 {ui.end_row();}
                    }
                });
                Target::Extend(self.studio.margins)
            };
            ui.horizontal_wrapped(|ui| {
                for (label,prompt) in [
                    ("延伸背景","natural continuation of the surrounding background, realistic photo, seamless light"),
                    ("补刘海",BANGS),
                    ("补缺发",RESTORE),
                    ("西装",SUIT),
                    ("衬衫","white linen shirt, natural fabric folds, realistic portrait photograph"),
                    ("晴空","clear blue sky, sparse white clouds, bright daylight, photorealistic"),
                    ("落日","golden sunset sky, warm soft light, realistic photography"),
                    ("布景","a softly lit botanical garden, soft green foliage, natural photographic bokeh")
                ] {
                    if ui.small_button(label).clicked() {self.studio.prompt=prompt.into();}
                }
            });
            ui.add(egui::TextEdit::multiline(&mut self.studio.prompt).char_limit(360)
                .desired_rows(3).desired_width(f32::INFINITY).hint_text("描述生成内容，建议用英文，或点击上方模板"));
            if ui.add_sized([ui.available_width(), theme::CONTROL_H],
                egui::Button::new("ChatGPT / Gemini 订阅修图…")).clicked() {
                self.subscription.begin(target,self.studio.prompt.clone(),self.photos[self.current].id);
            }
            if lumacore::studio::location().is_none() {
                ui.weak("本地生成需要解压 studio 组件。");
                return;
            }
            ui.separator();
            if ui.checkbox(&mut self.studio.fast,"快速试样 · LCM").changed() {
                self.studio.steps=if self.studio.fast {5} else {16};
            }
            ui.horizontal(|ui| {
                ui.label("步数");
                ui.add(egui::DragValue::new(&mut self.studio.steps).range(2..=40));
                ui.label("种子");
                ui.add(egui::DragValue::new(&mut self.studio.seed).range(0..=9999999));
                if ui.small_button("换一组").clicked() {self.studio.seed=(self.studio.seed+1)%10000000;}
            });
            ui.checkbox(&mut self.studio.legacy_noise,"沿用旧版噪声序列")
                .on_hover_text("同一种子可尝试两种初始噪声。两种模式均能使用 CPU，不会下载模型。");
            ui.weak("CPU 生成可能需要几分钟。结果另存为 PNG，不带导出水印。");
            let can_layer=index.is_some_and(|i|self.photo().and_then(|p|p.params.local_layers.get(i))
                .is_some_and(|l|l.action==lumacore::local::Action::Grade));
            if can_layer{
                ui.checkbox(&mut self.studio.as_layer,"保留当前调色，另存并回贴为独立图层");
            }
            let layer=can_layer && self.studio.as_layer;
            let ready=!self.studio.prompt.trim().is_empty() && (index.is_some() || self.studio.margins!=[0;4]);
            let button=egui::Button::new(if layer{"生成并回贴图层…"}else{"生成并另存新图…"}).min_size(egui::vec2(ui.available_width(),theme::CONTROL_H));
            if !ui.add_enabled(ready,button).clicked() {return;}
            let Some(photo)=self.photo() else {return};
            let stamp=layer.then(||crate::subscription::Stamp::new(photo,self.working_px,None));
            let stem=photo.path.file_stem().unwrap_or_default().to_string_lossy();
            let Some(path)=rfd::FileDialog::new().set_file_name(format!("{stem}-创意.png")).add_filter("PNG",&["png"]).save_file() else {return};
            let Some(job)=self.export_job(self.current,path) else {return};
            let spec=Request{target,prompt:self.studio.prompt.clone(),steps:self.studio.steps,seed:self.studio.seed,fast:self.studio.fast,legacy_noise:self.studio.legacy_noise};
            let (tx,result)=mpsc::channel();
            let cancel=Arc::new(AtomicBool::new(false));
            let flag=cancel.clone();
            let thread=std::thread::spawn(move|| {
                let _=tx.send(lumacore::studio::generate_result(&job.source_path,&job.output_path,&job.options,&spec,layer,&flag));
            });
            self.studio.pending=Some(Pending{cancel,result,started:Instant::now(),thread,target:stamp});
            self.status="正在本机生成，完成后自动导入结果".into();
            ui.ctx().request_repaint();
        });
        if focus {
            self.focus_group=None;
            response.header_response.scroll_to_me(Some(egui::Align::Center));
        }
    }
}
