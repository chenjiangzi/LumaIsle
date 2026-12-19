//! One-shot creative edits run outside the preview queue. The user explicitly
//! saves a new PNG. A layer must be reviewed and accepted on the same edit.
use std::{sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use eframe::egui;
use lumacore::studio::{Fabric,FillMode,Request,Target};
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

pub(crate) fn fabric_controls(ui:&mut egui::Ui,setting:&mut Option<Fabric>,source:crate::fabric_picker::Source<'_>){
    let _=wardrobe_controls(ui,setting,"统一衣色 · 本机校正",source);
}
pub(crate) fn wardrobe_controls(ui:&mut egui::Ui,setting:&mut Option<Fabric>,label:&str,source:crate::fabric_picker::Source<'_>)->Option<egui::Response>{
    let mut enabled=setting.is_some();
    if ui.checkbox(&mut enabled,label).on_hover_text(
        "仅在衣物选区内调整色调和亮度。建议从中等强度开始，注意检查领口、图案和肤色。"
    ).changed(){
        *setting=enabled.then(Fabric::default);
    }
    if let Some(value)=setting{
        ui.horizontal_wrapped(|ui|{
            for (name,rgb) in [("藏蓝",[45,62,97]),("炭灰",[62,63,69]),("可可",[126,89,75]),("酒红",[120,39,58]),("墨绿",[33,79,70])]{
                if ui.selectable_label(value.rgb==rgb,name).clicked(){value.rgb=rgb;}
            }
            ui.color_edit_button_srgb(&mut value.rgb);
        });
        crate::fabric_picker::controls(ui,value,source);
        return Some(ui.add(egui::Slider::new(&mut value.amount,0..=100).text("衣色强度").suffix("%")));
    }
    None
}

struct GeneratedPreview{
    output:lumacore::studio::Generation,
    review:Option<(crate::subscription::Stamp,egui::ColorImage)>,
}
struct Check {
    output:lumacore::studio::Generation,
    stamp:crate::subscription::Stamp,
    texture:egui::TextureHandle,
}
struct Pending {
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<Result<GeneratedPreview,String>>,
    started: Instant,
    thread: std::thread::JoinHandle<()>,
}

pub(crate) struct Studio {
    prompt: String,
    seed: u32,
    steps: u8,
    fast: bool,
    legacy_noise:bool,
    mode:FillMode,
    retry_flat:bool,
    fabric:Option<Fabric>,
    as_layer:bool,
    open: bool,
    margins: [u8;4],
    pending: Option<Pending>,
    check:Option<Check>,
}

impl Default for Studio {
    fn default() -> Self {
        Self { prompt:String::new(), seed:42, steps:16, fast:false, legacy_noise:false, mode:FillMode::Auto, retry_flat:true, fabric:None, as_layer:false, open:false, margins:[15,0,15,0], pending:None,check:None }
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
    fn review_generation(&mut self,ctx:&egui::Context){
        let Some(preview)=&self.studio.check else{return};
        let valid=preview.stamp.matches(self);
        let mut accept=false;let mut show=false;let mut open=true;let mut discard=false;
        egui::Window::new("本机生成 · 回贴前检查").id(egui::Id::new("generated-review"))
            .open(&mut open).default_width(492.).resizable(true).vscroll(true)
            .max_height((ctx.screen_rect().height()-96.).max(280.)).show(ctx,|ui|{
            ui.horizontal_wrapped(|ui|{
                ui.strong(format!("种子 {} · {} 次采样",preview.output.seed_used,preview.output.attempts));
                if let Some(warning)=preview.output.warning{ui.colored_label(theme::current(ctx).status_warn,warning);}
            });
            let mut original=false;
            if valid{
                let compare=ui.button("按住查看当前照片");
                original=compare.is_pointer_button_down_on();
            }else{ui.weak("当前照片、参数或工作尺寸已改变，未自动回贴。");}
            let texture=if original{
                self.photo().and_then(|p|p.texture.as_ref()).unwrap_or(&preview.texture)
            }else{&preview.texture};
            let size=texture.size_vec2();
            let scale=(ui.available_width()/size.x).min((ctx.screen_rect().height()*0.52)/size.y);
            ui.add(egui::Image::new(texture).fit_to_exact_size(size*scale).corner_radius(6));
            ui.small("请检查轮廓、光线、领口和手臂。关闭窗口会保留导出的文件，不会改动工程。");
            ui.horizontal_wrapped(|ui|{
                accept=ui.add_enabled(valid,egui::Button::new("添加为独立图层")).clicked();
                show=ui.button("作为新图打开").clicked();
                discard=ui.button("不回贴").clicked();
            });
        });
        if accept {
            self.accept_studio_layer(ctx);
        } else if show||discard||!open {
            if let Some(check)=self.studio.check.take(){
                if show {self.loader.submit(vec![check.output.merged]);}
                else{self.note(format!("未回贴。成片保存在 {}",check.output.merged.display()));}
            }
        }
    }

    pub(crate) fn preview_studio_layer(&mut self,ctx:&egui::Context,stamp:crate::subscription::Stamp,
        image:egui::ColorImage, output:lumacore::studio::Generation){
        let texture=ctx.load_texture("generated-review",image,egui::TextureOptions::LINEAR);
        self.studio.check=Some(Check{output,stamp,texture});
        self.note("成片已保存，确认后才会回贴。".into());
        ctx.request_repaint();
    }

    pub(crate) fn accept_studio_layer(&mut self,ctx:&egui::Context){
        let Some(check)=self.studio.check.take() else{return};
        if !check.output.layer.is_some_and(|path|crate::subscription::attach_layer(self,check.stamp,path)){
            self.note("图层或照片已变化，回贴已取消。".into());
            return;
        }
        self.clear_local_canvas(ctx);
        self.set_rail_tab(RailTab::Color);
        self.panel_query.clear();
        self.show_original=false;
        self.split_ab=false;
        self.focus_group=Some(23);
        self.focus_frames=6;
        if let Some(p)=self.photo(){
            ctx.data_mut(|d|d.insert_temp(egui::Id::new(("picture-layers",p.id.0)),p.params.image_layers.len()-1));
        }
        self.note("本机生成已作为独立图层回贴，可撤销。".into());
    }
    pub(crate) fn poll_studio(&mut self, ctx:&egui::Context) {
        self.review_generation(ctx);
        let Some(job)=&self.studio.pending else {return};
        match job.result.try_recv() {
            Ok(Ok(GeneratedPreview{output,review}))=>{
                if job.cancel.load(Ordering::Relaxed){
                    self.note(format!("已取消回贴。成片已写入 {}",output.merged.display()));
                }else if let Some((stamp,image))=review{
                    self.preview_studio_layer(ctx,stamp,image,output);
                }else{
                    self.note(format!("{}生成结果已另存为 {}",output.warning.unwrap_or(""),output.merged.display()));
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
            if self.studio.check.is_some(){ui.weak("请先检查上一张本机生成结果。");return;}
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
            if index.is_some() && !self.studio.legacy_noise{
                ui.horizontal_wrapped(|ui|{
                    ui.label("本机取景");
                    for (v,name) in [(FillMode::Auto,"自动"),(FillMode::Object,"新增物体"),(FillMode::Original,"原始")]{
                        ui.selectable_value(&mut self.studio.mode,v,name);
                    }
                });
                if self.studio.mode!=FillMode::Original{
                    ui.checkbox(&mut self.studio.retry_flat,"只生成色块时，本机最多重试一次")
                      .on_hover_text("只在新增物体模式生效。不会上传，也不会额外调用订阅服务。");
                }
            }
            if ui.checkbox(&mut self.studio.fast,"快速试样 · LCM").changed() {
                self.studio.steps=if self.studio.fast {6} else {16};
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
                ui.checkbox(&mut self.studio.as_layer,"保留当前调色，预览后回贴为独立图层");
            }
            let layer=can_layer && self.studio.as_layer;
            let outfit=index.is_some_and(|i|self.photo().and_then(|p|p.params.local_layers.get(i)).is_some_and(|l|l.shape==Shape::Clothes));
            if outfit{fabric_controls(ui,&mut self.studio.fabric,crate::fabric_picker::Source::Photos(&self.photos,self.current));}
            let ready=!self.studio.prompt.trim().is_empty() && (index.is_some() || self.studio.margins!=[0;4]);
            let button=egui::Button::new(if layer{"生成并检查图层…"}else{"生成并另存新图…"}).min_size(egui::vec2(ui.available_width(),theme::CONTROL_H));
            if !ui.add_enabled(ready,button).clicked() {return;}
            let Some(photo)=self.photo() else {return};
            let stamp=layer.then(||crate::subscription::Stamp::new(photo,self.working_px,None));
            let stem=photo.path.file_stem().unwrap_or_default().to_string_lossy();
            let Some(path)=rfd::FileDialog::new().set_file_name(format!("{stem}-创意.png")).add_filter("PNG",&["png"]).save_file() else {return};
            let Some(job)=self.export_job(self.current,path) else {return};
            let spec=Request{target,prompt:self.studio.prompt.clone(),steps:self.studio.steps,seed:self.studio.seed,fast:self.studio.fast,legacy_noise:self.studio.legacy_noise,mode:self.studio.mode,retry_flat:self.studio.retry_flat,fabric:if outfit{self.studio.fabric}else{None}};
            let (tx,result)=mpsc::channel();
            let cancel=Arc::new(AtomicBool::new(false));
            let flag=cancel.clone();
            let thread=std::thread::spawn(move|| {
                let result=lumacore::studio::generate_result(&job.source_path,&job.output_path,&job.options,&spec,layer,&flag).and_then(|output|{
                    let review=if let Some(stamp)=stamp{
                        let im=lumacore::io::load(&output.merged)?.img.fit_within(1024);
                        Some((stamp,egui::ColorImage::from_rgb([im.w,im.h],&im.to_u8())))
                    }else{None};
                    Ok(GeneratedPreview{output,review})
                });
                let _=tx.send(result);
            });
            self.studio.pending=Some(Pending{cancel,result,started:Instant::now(),thread});
            self.status="正在本机生成，完成后可检查结果".into();
            ui.ctx().request_repaint();
        });
        if focus {
            self.focus_group=None;
            response.header_response.scroll_to_me(Some(egui::Align::Center));
        }
    }
}
