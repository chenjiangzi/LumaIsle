//! User-initiated subscription editing. Preparing and restoring a task are
//! offline. The send button uses exactly the bytes shown in the preview.
use std::{
    path::{Path,PathBuf},
    sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}},
    time::{Duration,Instant},
};
use eframe::egui::{self,Vec2,RichText};
use lumacore::{io, layers::ImageLayer,studio::{exchange::{self,Task,Output},Target}};
use crate::{gui::{App,Photo,RailTab},preview::{PhotoId,PreviewFrame},theme,widgets};
mod portrait;
mod series;
mod poses;
mod wardrobe;
mod queue;
use series::{Style,EdgeEditor};
pub(crate) use portrait::Portrait;
use portrait::Guide;

#[derive(Clone,Copy,PartialEq,Debug)]
pub(crate) struct Stamp {
    photo:PhotoId,
    revisions:[u64;3],
    working:u32,
    index:Option<usize>,
}

impl Stamp {
    pub(crate) fn new(photo:&Photo,working:u32,index:Option<usize>)->Self {
        Self{photo:photo.id,revisions:[photo.source_rev,photo.crop_rev,photo.recipe_gen],working,index}
    }

    pub(crate) fn matches(self,app:&App)->bool {
        app.photo().is_some_and(|p| self==Self::new(p,app.working_px,self.index)
            && self.index.is_none_or(|i| i<p.params.local_layers.len()))
    }
}

struct Preview {
    frame:egui::ColorImage,
    texture:Option<egui::TextureHandle>,
    size:(usize,usize),
}

impl Preview {
    fn new(img:lumacore::image::ImageF)->Self {
        Self::with_limit(img,720)
    }

    fn with_limit(img:lumacore::image::ImageF,max_side:usize)->Self {
        let size=(img.w,img.h);
        let frame=PreviewFrame::from_image_f(&img.fit_within(max_side)).into_color_image();
        Self{frame,texture:None,size}
    }

    fn draw(&mut self,ui:&mut egui::Ui,label:&str,w:f32,h:f32) {
        let tex=self.texture.get_or_insert_with(||ui.ctx().load_texture(
            "subscription-preview",self.frame.clone(),egui::TextureOptions::LINEAR));
        let (rect,_)=ui.allocate_exact_size(Vec2::new(w,h),egui::Sense::hover());
        let s=tex.size_vec2();
        let size=s*(w/s.x).min(h/s.y);
        ui.painter().rect_filled(rect,theme::RADIUS,egui::Color32::from_gray(20));
        ui.painter().image(tex.id(),egui::Rect::from_center_size(rect.center(),size),
            egui::Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.,1.)),egui::Color32::WHITE);
        ui.small(format!("{label}  {} × {}",self.size.0,self.size.1));
    }
}

struct Review {
    task:Task,
    images:Arc<Vec<Vec<u8>>>,
    previews:Vec<Preview>,
    stamp:Option<Stamp>,
    output:Option<(Output,Preview)>,
    downloaded:Option<PathBuf>,
    crop:bool,
    conversation:Option<String>,
    refine:EdgeEditor,
    warnings:Vec<String>,
}

impl Review {
    fn new(task:Task,stamp:Option<Stamp>)->Result<Self,String> {
        let images=exchange::uploads(&task)?;
        let mut previews=Vec::new();
        for bytes in &images {previews.push(Preview::new(io::decode(bytes)?.img));}
        let conversation=crate::gemini_app::last_conversation(&task.dir);
        Ok(Self{task,images:Arc::new(images),previews,stamp,output:None,downloaded:None,crop:false,conversation,refine:EdgeEditor::default(),warnings:Vec::new()})
    }
}

enum Done {
    Queued(queue::Finished),
    QueuePreview(usize,Review),
    Style(Style),
    Prepared(Review),
    Imported(PathBuf,Result<(Output,Preview,Vec<String>),String>),
    Info(String),
}

struct Work {
    started:Instant,
    title:&'static str,
    progress:Option<mpsc::Receiver<&'static str>>,
    cancel:Arc<AtomicBool>,
    rx:mpsc::Receiver<Result<Done,String>>,
}

const GEMINI_APP: &str = "https://gemini.google.com/app";

#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Provider {
    #[default]
    GeminiApp,
    ChatGpt,
    Antigravity,
}

fn copy_attachments(review: &Review) -> Result<(),String> {
    let paths=exchange::verified_upload_paths(&review.task,&review.images)?;
    let mut clipboard=arboard::Clipboard::new().map_err(|e|format!("无法打开剪贴板，{e}"))?;
    let set=clipboard.set();
    #[cfg(windows)]
    let set={
        use arboard::SetExtWindows;
        set.exclude_from_cloud().exclude_from_history()
    };
    set.file_list(&paths).map_err(|e|format!("复制附件失败，请从上传目录拖入，{e}"))
}

pub(crate) struct Desk {
    pub open:bool,
    provider:Provider,
    guide:Option<Guide>,
    style:Option<Style>,
    queue:queue::Queue,
    page:usize,
    wardrobe:wardrobe::Wardrobe,
    library_kind:usize,
    poses:poses::Poses,
    pose_prompt:String,
    library_return:usize,
    work_dir:Option<PathBuf>,
    photo:Option<PhotoId>,
    scope:usize,
    preserve_grade:bool,
    index:usize,
    sides:[u8;4],
    prompt:String,
    job:Option<Work>,
    review:Option<Review>,
    window:Option<egui::Rect>,
    error:Option<String>,
    info:String,
    confirm:bool,
}

impl Default for Desk {
    fn default()->Self {
        Self{open:false,provider:Provider::default(),guide:None,style:None,work_dir:None,photo:None,scope:0,preserve_grade:true,index:0,sides:[15,0,15,0],
            queue:Default::default(),page:0,wardrobe:Default::default(),library_kind:0,poses:Default::default(),
            pose_prompt:"按图3统一西装、衬衣、纽扣和材质。按图1姿态调整袖口与褶皱，保持原人物的面部、发型、手势和背景。".into(),library_return:0,
            prompt:String::new(),job:None,review:None,window:None,error:None,info:String::new(),confirm:false}
    }
}

fn imported(task:&Task,path:PathBuf,settings:exchange::Refine,cancel:&AtomicBool)->Done {
    let res=lumacore::studio::quality::inspect(task,&path,cancel).and_then(|warnings|{
        let output=exchange::finish_refined(task,&path,&settings,cancel)?;
        let image=io::load(&output.merged)?;
        Ok((output,Preview::with_limit(image.img,2048),warnings))
    });
    Done::Imported(path,res)
}

fn open_dir(path:&Path)->Result<(),String> {
    if !path.is_dir(){return Err("没有找到任务目录".into());}
    #[cfg(windows)]
    let explorer=PathBuf::from(std::env::var_os("SystemRoot").ok_or("没有找到系统目录")?).join("explorer.exe");
    #[cfg(not(windows))]
    let explorer="xdg-open";
    std::process::Command::new(explorer).arg(path).spawn().map(|_|()).map_err(|e|e.to_string())
}

impl Desk {
    pub fn open_panel(&mut self,name:&str) {
        self.open=true;
        self.confirm=false;
        self.page=match name {"同人换装"=>1,"参考库"=>2,"生成队列"=>3,_=>0};
        self.provider=match name {
            "ChatGPT"=>Provider::ChatGpt,
            "Antigravity"=>Provider::Antigravity,
            _=>Provider::GeminiApp,
        };
    }

    pub fn stop(&mut self) {
        self.queue.pause();
        self.poses.stop();
        if let Some(job)=self.job.take(){ job.cancel.store(true,Ordering::Relaxed); }
    }

    fn start(&mut self,title:&'static str,run:impl FnOnce(&AtomicBool)->Result<Done,String>+Send+'static) {
        if self.job.is_some(){return;}
        self.error=None;
        self.info.clear();
        self.confirm=false;
        let (tx,rx)=mpsc::channel();
        let cancel=Arc::new(AtomicBool::new(false));
        let flag=cancel.clone();
        std::thread::spawn(move||{let _=tx.send(run(&flag));});
        self.job=Some(Work{started:Instant::now(),title,cancel,rx,progress:None});
    }

    fn gemini_app(&mut self,check:bool,recover:Option<String>) {
        if self.provider!=Provider::GeminiApp || self.job.is_some(){return;}
        let input=if check {None} else {
            let Some(review)=&self.review else{return};
            Some((review.task.clone(),review.images.clone(),review.refine.settings(review.crop)))
        };
        let (tx,rx)=mpsc::channel();
        self.start("正在连接 Chrome 助手",move |flag|{
            let progress=|label|{let _=tx.send(label);};
            if let Some((task,images,crop))=input {
                let path=if let Some(id)=recover {
                    crate::gemini_app::recover(&task,&id,flag,progress)?
                }else{
                    crate::gemini_app::run(Some(&task),&images,flag,progress)?.ok_or("没有返回图片")?
                };
                progress("正在合成回图");
                Ok(imported(&task,path,crop,flag))
            } else {
                crate::gemini_app::run(None,&[],flag,progress)?;
                Ok(Done::Info("Chrome 助手与 Gemini 新对话已连接，未上传图片。".into()))
            }
        });
        if let Some(job)=&mut self.job {job.progress=Some(rx);}
    }

    pub fn begin(&mut self,target:Target,prompt:String,id:PhotoId) {
        self.open=true;
        if self.busy(){return;}
        self.page=0;
        self.preserve_grade=true;
        self.review=None;
        self.error=None;
        self.info.clear();
        self.confirm=false;
        self.photo=Some(id);
        self.prompt=prompt;
        self.guide=None;
        match target {
            Target::Selection(i)|Target::Bounded(i,_)=>{self.scope=1;self.index=i;}
            Target::Extend(sides)=>{self.scope=2;self.sides=sides;}
        }
    }

    pub fn restore(&mut self,dir:&Path) {
        self.open=true;
        if self.busy(){return;}
        self.page=0;
        let path=dir.to_owned();
        self.start("打开任务",move |_|Ok(Done::Prepared(Review::new(exchange::load(&path)?,None)?)));
    }

    pub fn restore_queue(&mut self,folder:&Path) {
        self.open_panel("生成队列");
        match self.queue.restore_folder(folder){
            Ok(count)=>self.info=format!("已读取 {count} 个本地任务，请逐张核对。"),
            Err(err)=>self.error=Some(err),
        }
    }

    fn import(&mut self,path:PathBuf) {
        let Some(review)=&self.review else{return};
        let task=review.task.clone();
        let crop=review.refine.settings(review.crop);
        self.start("合成回图",move |flag|Ok(imported(&task,path,crop,flag)));
    }

    pub fn accept_drop(&mut self,ctx:&egui::Context,files:&[egui::DroppedFile])->bool {
        if !self.open || !self.window.is_some_and(|r|ctx.pointer_latest_pos().is_some_and(|p|r.contains(p))) {return false;}
        if self.busy(){return true;}
        if files.len()!=1 {self.error=Some("一次请拖入一张回图或一个任务目录".into());return true;}
        let Some(path)=files[0].path.as_ref() else {return true};
        if self.page==3 && path.is_dir(){
            let name=path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            self.error=self.queue.add(path.clone(),None,name).err();
        }
        else if path.is_dir(){self.restore(path);}
        else if self.page!=0{self.error=Some("请切回单张修图再导入已下载的成片".into());}
        else if self.review.is_some(){self.import(path.clone());}
        else {self.error=Some("请先准备或打开一个任务".into());}
        true
    }

    fn poll(&mut self,app:&mut App,ctx:&egui::Context) {
        let Some(job)=&self.job else{return};
        let result=match job.rx.try_recv(){
            Ok(v)=>v,
            Err(mpsc::TryRecvError::Empty)=>{ctx.request_repaint_after(Duration::from_millis(230));return;}
            Err(_)=>Err("任务中断，请重新打开任务目录".into()),
        };
        self.job=None;
        if self.queue.current_task(){
            let outcome=match result{
                Ok(Done::Queued(finished))=>Ok(finished),
                Err(reason)=>Err(reason),
                _=>Err("任务状态异常，请检查原对话".into()),
            };
            self.queue.complete(outcome);
            if !self.queue.active(){
                self.info="队列已停止，请查看各张结果与复核提示。".into();
                if !self.open{app.note(self.info.clone());}
            }
            return;
        }
        if let Some(r)=&mut self.review {r.conversation=crate::gemini_app::last_conversation(&r.task.dir);}
        match result {
            Ok(Done::QueuePreview(index,review))=>self.queue.checked(index,review),
            Ok(Done::Queued(_))=>self.error=Some("队列已变化，请从任务目录查看结果。".into()),
            Ok(Done::Style(style))=>{
                if self.page==1 && !style.prompt.is_empty(){self.pose_prompt=style.prompt.clone();}
                self.style=Some(style);
                self.info="已锁定同组参考，切换照片后重新选区。".into();
            }
            Ok(Done::Prepared(review))=>{
                self.info=if review.conversation.is_some() || review.task.dir.join("private/queue-sent").is_file(){
                    "已有提交记录，请先取回原对话或查看已下载的成片。".into()
                }else{"已在本地准备，尚未发送".into()};
                self.review=Some(review);
            }
            Ok(Done::Imported(path,result))=>if let Some(r)=&mut self.review {
                r.downloaded=Some(path);
                match result {
                    Ok((output,preview,warnings))=>{
                        r.warnings=warnings;
                        r.refine.commit();
                        r.output=Some((output,preview));
                        self.info="已合成并另存，请检查构图和边缘".into();
                    }
                    Err(e)=>{self.error=Some(e);}
                }
            }
            Ok(Done::Info(s))=>self.info=s,
            Err(e)=>self.error=Some(e),
        }
        if !self.open {app.note("订阅修图任务已返回，点“订阅修图”查看".into());}
    }

    fn prepare(&mut self,app:&mut App,dir:PathBuf) {
        let Some(photo)=app.photo() else{return};
        let index=(self.scope==1 && self.guide.is_none()).then_some(self.index);
        // Reuse a grading mask without removing its visible adjustments from
        // the source or disabling that grade when the result is attached.
        let keep=index.is_some_and(|i|self.preserve_grade && photo.params.local_layers.get(i)
            .is_some_and(|l|l.enabled && l.action==lumacore::local::Action::Grade));
        let stamp=Stamp::new(photo,app.working_px,index.filter(|_|!keep));
        let Some(mut job)=app.export_job(app.current,dir.join("merged.png")) else{return};
        let Some(photo)=app.photo() else{return};
        let target=if let Some(guide)=&self.guide {
            match guide.target(photo,&mut job.options.params.local_layers) {
                Ok(t)=>Some(t),
                Err(reason)=>{self.error=Some(reason.into());return;}
            }
        }else if self.scope==2 {Some(Target::Extend(self.sides))}
        else if let Some(i)=index.filter(|_|keep){
            match lumacore::studio::preserve_grade(&mut job.options,Target::Selection(i)) {
                Ok(target)=>Some(target),
                Err(reason)=>{self.error=Some(reason);return;}
            }
        }else {index.map(Target::Selection)};
        let prompt=self.prompt.clone();
        let style=self.series_kind().and_then(|k|self.style.as_ref().filter(|s|s.image.kind==k))
            .map(|s|Arc::clone(&s.image));
        if let Some(active)=&mut self.style {
            if style.is_some(){active.prompt=prompt.clone();}
        }
        self.work_dir=Some(dir.clone());
        self.start("准备本地图片",move |cancel|{
            let task=match target {
                Some(t) if style.is_some()=>exchange::prepare_series(&job.source_path,&dir,&job.options,t,&prompt,style.as_ref().unwrap(),cancel)?,
                Some(t)=>exchange::prepare(&job.source_path,&dir,&job.options,t,&prompt,cancel)?,
                None=>exchange::prepare_full(&job.source_path,&dir,&job.options,&prompt,cancel)?,
            };
            Ok(Done::Prepared(Review::new(task,Some(stamp))?))
        });
    }

    fn send(&mut self,resume:Option<String>) {
        let google=match self.provider {
            Provider::GeminiApp=>return,
            Provider::Antigravity=>true,
            Provider::ChatGpt=>false,
        };
        let Some(review)=&self.review else{return};
        let task=review.task.clone();
        let images=review.images.clone();
        if review.task.reference.is_some(){self.error=Some("同组参考图只发送给 Gemini App。".into());return;}
        let crop=review.refine.settings(review.crop);
        self.start(if google {"Gemini · Antigravity"} else {"ChatGPT · Magpie"},move |flag|{
            let path=if google {
                crate::google_image::generate(&task,&images,flag)?
            }else{
                crate::magpie_image::generate(&task,&images,resume.as_deref(),flag)?
            };
            Ok(imported(&task,path,crop,flag))
        });
    }

    fn compose(&mut self,ui:&mut egui::Ui,app:&mut App) {
        let Some(p)=app.photo() else {
            ui.weak("先导入一张照片，或打开之前的订阅任务。");
            return;
        };
        if self.photo!=Some(p.id) {
            self.change_photo(p);
        }
        let mut scope=self.scope;
        if widgets::segmented_tabs(ui,&["整张照片","局部选区","向外扩图","人像修图"],&mut scope) {
            if scope==3 {
                self.choose_portrait(p,Portrait::Hair,None);
            }else{
                self.scope=scope;
                if self.guide.take().is_some(){self.prompt.clear();}
            }
            self.error=None;
            self.info.clear();
        }
        let mut ready=true;
        let pal=theme::current(ui.ctx());
        match scope {
            3=>{
                let mut which=self.guide.as_ref().map_or(0,|g|g.kind as usize);
                if widgets::segmented_tabs(ui,&Portrait::LABELS,&mut which) {
                    self.choose_portrait(p,Portrait::ALL[which],None);
                }
                if let Some(kind)=self.guide.as_ref().filter(|g|!g.matches(p)).map(|g|g.kind){
                    self.guide=Some(Guide::new(p,kind,None));
                    self.info="原图或裁切已变化，请重新指定区域。".into();
                }
                ready=self.guide.as_mut().is_some_and(|g|g.draw(ui,p,app.working_px));
                self.style_controls(ui);
            }
            1=>{
                let layers=&p.params.local_layers;
                if layers.is_empty(){
                    ui.weak("当前照片还没有蒙版。先在“局部调色”画选区，再点“订阅修图”。");
                    if ui.button("去选区点修").clicked(){
                        app.set_rail_tab(RailTab::Color);
                        app.panel_query.clear();
                        app.focus_group=Some(lumacore::groups::LOCAL_ADJUSTMENTS);
                        app.focus_frames=6;
                        self.open=false;
                    }
                    return;
                }
                self.index=self.index.min(layers.len()-1);
                let name=|i:usize|format!("{}  ·  {}",i+1,crate::panels_ui::local_adjustments::layer_name(&layers[i]));
                egui::ComboBox::from_id_salt("subscription-region").width(ui.available_width())
                    .selected_text(name(self.index)).show_ui(ui,|ui|{
                        for i in 0..layers.len(){ui.selectable_value(&mut self.index,i,name(i));}
                    });
                if layers[self.index].action==lumacore::local::Action::Grade && layers[self.index].enabled {
                    ui.checkbox(&mut self.preserve_grade,"保留当前局部调色，用同一蒙版生成");
                }
                ui.weak("回图时用原始羽化边缘保护选区外像素。");
            }
            2=>{
                ui.horizontal_wrapped(|ui|{
                    for (i,label) in ["左","上","右","下"].iter().enumerate(){
                        ui.label(*label);
                        ui.add(egui::DragValue::new(&mut self.sides[i]).range(0..=60).suffix("%"));
                    }
                });
                ready=self.sides!=[0;4];
                ui.weak("扩图会发送完整工作画面，回图后原画幅保持不变。");
            }
            _=>{ui.weak("发送整张工作图。若只修局部，建议先建立蒙版。");}
        }
        ui.add_space(4.);
        ui.label(RichText::new("编辑要求").strong());
        if let Some(guide)=&self.guide {
            ui.horizontal_wrapped(|ui|{
                for &(title,text) in guide.kind.styles() {
                    if ui.small_button(title).clicked(){self.prompt=text.into();}
                }
            });
        } else {ui.horizontal_wrapped(|ui|{
            for (title,text) in [
                ("补刘海","补上轻薄自然的空气刘海，保留细碎发丝和原本发色，眉眼、脸型和皮肤纹理保持不变。"),
                ("修发缝","用周围自然发丝补齐稀疏的发缝，保持发色、分缝方向和脸部轮廓。"),
                ("换西装","将衣服换成深蓝色合身西装，保留手臂、首饰、姿势和面部，保持遮挡关系和真实衣料纹理。"),
                ("自然布景","将背景换成柔和逆光下的花园，匹配人物原有光线和景深，保留发丝、手指和面部。"),
                ("延伸画面","自然延续边缘的景物和透视，保持现场光线、材质与景深，不新增人物或文字。")
            ] {
                if ui.small_button(title).clicked(){self.prompt=text.into();}
            }
        });}
        ui.add(egui::TextEdit::multiline(&mut self.prompt).desired_width(f32::INFINITY)
            .desired_rows(3).char_limit(700).hint_text("写清要修改的内容，以及需要保留的细节"));
        ui.add_space(4.);
        ui.colored_label(pal.text_secondary,"先在本机生成预览，核对后再发送。");
        let btn=egui::Button::new(RichText::new("准备图片并预览…").strong().color(egui::Color32::WHITE))
            .fill(pal.accent).min_size(Vec2::new(ui.available_width(),32.));
        if ui.add_enabled(ready&&!self.prompt.trim().is_empty(),btn).clicked(){
            let folder=self.work_dir.clone().filter(|p|p.is_dir()).or_else(||
                rfd::FileDialog::new().set_title("选择工作目录，光屿将在其中新建独立任务").pick_folder());
            if let Some(dir)=folder{self.prepare(app,dir);}
        }
        if let Some(dir)=&self.work_dir {
            if ui.small_button("更换工作目录…").on_hover_text(dir.display().to_string()).clicked() {
                if let Some(folder)=rfd::FileDialog::new().set_directory(dir).pick_folder(){self.work_dir=Some(folder);}
            }
        }
    }

    pub(crate) fn busy(&self)->bool { self.job.is_some() || self.queue.active() }

    pub(crate) fn available_for_trial(&self)->bool{
        !self.busy() && self.review.as_ref().is_none_or(|r|r.output.is_some()&&!r.refine.dirty())
    }

    fn review_controls(&mut self,ui:&mut egui::Ui,app:&mut App) {
        let kind=self.series_kind();
        let Some(r)=self.review.as_mut() else{return};
        let pal=theme::current(ui.ctx());
        let [x,y,w,h]=r.task.rect;
        let whole=x==0 && y==0 && w==r.task.width && h==r.task.height;
        let label=if r.task.is_extend {"扩图 · 含完整原画面"} else if whole {"整张工作图"} else {"局部裁块"};
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).strong().color(if whole {pal.status_warn}else{pal.accent_hover}));
            ui.weak(format!("工作画幅 {} × {}",r.task.width,r.task.height));
        });
        let preview_h=(ui.ctx().screen_rect().height()*0.165).clamp(86.,160.);
        if let Some((output,preview))=&mut r.output {
            for warning in &r.warnings {ui.colored_label(pal.status_warn,warning);}
            if !r.task.full && !r.task.is_extend {
                if r.refine.draw(ui,preview,&r.task,r.previews.get_mut(2),preview_h) {
                    let path=r.downloaded.clone();
                    if let Some(path)=path{self.import(path);}
                    return;
                }
                if r.refine.dirty(){
                    ui.weak("点击「本地重新合成」应用修改，不会再次生成。");
                    return;
                }
            }else{preview.draw(ui,"本地合成",ui.available_width(),preview_h);}
            if let (Some(k),Some(path))=(r.task.reference.or(kind.filter(|_|r.stamp.is_some())),output.layer.clone()) {
                if ui.button("将本次图层设为同组参考").on_hover_text("只提取图层可见区域，下一张基于同一参考重新建立选区").clicked(){
                    self.load_style(k,path);
                    return;
                }
            }
            let can_attach=r.stamp.is_some_and(|s|s.matches(app)) && output.layer.is_some();
            if !can_attach && output.layer.is_some() {
                ui.weak("来源或编辑状态已改变。为防止贴错照片，请打开合成图。");
            }
            let mut attach=false;
            let mut grade=false;
            if output.layer.is_some(){
                grade=ui.add_enabled(can_attach && !app.ai_running() && app.ai_pending.is_none(),
                    egui::Button::new("添加图层并转到 AI 精调…").min_size(Vec2::new(ui.available_width(),theme::CONTROL_H)))
                    .on_hover_text("仅把结果作为可编辑图层添加并打开助手。不会自动上传或请求模型。").clicked();
            }
            let mut show=false;
            ui.horizontal(|ui|{
                let width=(ui.available_width()-theme::GAP)*0.5;
                ui.spacing_mut().item_spacing.x=theme::GAP;
                attach=ui.add_enabled(can_attach,egui::Button::new("添加为图片图层")
                    .min_size(Vec2::new(width,theme::CONTROL_H))).clicked();
                show=ui.add_sized([width,theme::CONTROL_H],egui::Button::new("打开合成图")).clicked();
            });
            if attach || grade {
                if let (Some(stamp),Some(path))=(r.stamp,&output.layer) {
                    if attach_layer(app,stamp,path.clone()) {
                        r.stamp=None;
                        app.clear_local_canvas(ui.ctx());
                        app.set_rail_tab(RailTab::Color);
                        app.focus_group=Some(23);
                        app.focus_frames=6;
                        app.show_original=false;
                        app.split_ab=false;
                        app.crop_overlay=false;
                        if let Some(p)=app.photo() {
                            let id=egui::Id::new(("picture-layers",p.id.0));
                            ui.ctx().data_mut(|d| d.insert_temp(id,p.params.image_layers.len()-1));
                        }
                        self.open=false;
                        if grade{
                            let n=app.photo().unwrap().params.image_layers.len();
                            app.open_layer_assistant(n);
                        }
                        app.note("已添加独立图层，可撤销。请保留任务目录中的图层文件。".into());
                        return;
                    }
                }
            }
            if show {
                app.loader.submit(vec![output.merged.clone()]);
                self.open=false;
                return;
            }
            ui.horizontal(|ui|{
                if ui.button("查看文件").clicked(){self.error=open_dir(&r.task.dir).err();}
                if ui.button("返回任务 · 再试一张").clicked(){r.output=None;self.info.clear();}
            });
            return;
        }
        let cols=r.previews.len();
        let width=(ui.available_width() - theme::GAP*(cols-1) as f32)/cols as f32;
        ui.horizontal_top(|ui|{
            ui.spacing_mut().item_spacing.x=theme::GAP;
            for (i,p) in r.previews.iter_mut().enumerate() {
                ui.allocate_ui_with_layout(Vec2::new(width,preview_h+22.),egui::Layout::top_down(egui::Align::Center),|ui|{
                    p.draw(ui,match i {0=>"图 1 · 原图",1=>"图 2 · 蒙版",_=>"图 3 · 同组参考"},width,preview_h);
                });
            }
        });
        egui::CollapsingHeader::new("查看完整提示词").default_open(ui.ctx().screen_rect().height()>780.).show(ui,|ui| {
            ui.label(&r.task.prompt);
        });
        let mut send=false;
        let mut resume=None;
        let app_mode=self.provider==Provider::GeminiApp;
        if r.task.reference.is_some() && !app_mode {
            ui.colored_label(pal.status_warn,"此任务含第 3 张参考图，请切换到 Gemini App 或移除参考后重新准备。");
            return;
        }
        if app_mode {
            let btn=egui::Button::new(RichText::new("一键修图 · Gemini App").strong().color(egui::Color32::WHITE))
                .fill(pal.accent).min_size(Vec2::new(ui.available_width(),32.));
            ui.weak(format!("点击即将 {cols} 张预览图和提示词发送到 Chrome 中的 Gemini 账号，使用应用额度。成片自动下载并合成。"));
            let submitted=r.conversation.is_some() || r.task.dir.join("private/queue-sent").is_file();
            if submitted {
                if !self.confirm{
                    if ui.small_button("再次生成…").clicked(){self.confirm=true;}
                }else{
                    ui.colored_label(pal.status_warn,"这份任务已有提交记录，再次生成会使用新额度。");
                    ui.horizontal(|ui|{
                        if ui.button("取消").clicked(){self.confirm=false;}
                        send=ui.button("确认重新生成").clicked();
                    });
                }
            }else{send=ui.add(btn).clicked();}
            if !submitted && ui.button("加入队列 · 已核对附件").clicked(){
                self.add_current(app);
                return;
            }
            if let Some(id)=&r.conversation {
                if ui.button("取回上次成片 · 不重新生成").clicked(){resume=Some(id.clone());}
            }
        } else {
            let provider=if self.provider==Provider::Antigravity {
                ui.weak("使用 Antigravity 额度，已关闭额外积分回退。单图可能内部尝试多次。");
                "Antigravity"
            } else {
                ui.weak("由本机 Magpie 使用 codex/gpt-image-2。结果在 Magpie 暂存，链接一小时内可访问。");
                "ChatGPT"
            };
            if !self.confirm {
                let btn=egui::Button::new(RichText::new(format!("用 {provider} 生成一张…")).strong().color(egui::Color32::WHITE))
                    .fill(pal.accent).min_size(Vec2::new(ui.available_width(),32.));
                if ui.add(btn).clicked(){self.confirm=true;}
            } else {
                ui.colored_label(pal.status_warn,format!("确认将上面的 {cols} 张图片和提示词发送给 {provider}？将消耗 {provider} 额度。"));
                if ui.ctx().screen_rect().height()<=780. {ui.label(&r.task.prompt);}
                ui.horizontal(|ui| {
                    if ui.button("取消").clicked(){self.confirm=false;}
                    send=ui.button("确认发送").clicked();
                });
            }
            if self.provider==Provider::ChatGpt {
                if let Some(id)=last_id(&r.task.dir) {
                    if ui.small_button("取回上次任务 · 不重新生成").on_hover_text(&id).clicked(){resume=Some(id);}
                }
            }
        }
        let mut import=None;
        ui.separator();
        ui.horizontal_wrapped(|ui|{
            if ui.button("复制提示词").clicked() {
                ui.ctx().copy_text(r.task.prompt.clone());
                self.error=None;
                self.info="已复制提示词，可粘贴到官网对话框".into();
            }
            if app_mode && ui.button("复制附件").clicked(){
                self.error=copy_attachments(r).err();
                if self.error.is_none(){
                    self.info="附件已复制，在 Gemini 输入框按 Ctrl + V 粘贴。".into();
                    ui.ctx().open_url(egui::OpenUrl::new_tab(GEMINI_APP));
                }
            }
            if ui.button("打开上传目录").clicked(){self.error=open_dir(&r.task.dir.join("upload")).err();}
            if self.provider==Provider::ChatGpt && ui.button("打开 ChatGPT 网页").clicked(){
                ui.ctx().open_url(egui::OpenUrl::new_tab("https://chatgpt.com/"));
            }
        });
        if app_mode {
            ui.weak("以上为手动备用工具。自动修图时请勿切换该对话或同时下载其他 Gemini 图片。");
        } else if self.provider==Provider::ChatGpt {
            ui.weak("网页备用方式 · 只上传 upload 文件夹里的 PNG，发送提示词后把下载的成片拖到此窗口。");
        }
        ui.horizontal_wrapped(|ui|{
            if ui.button("选择下载的成片…").clicked(){
                import=rfd::FileDialog::new().add_filter("返回图片",&["png","jpg","jpeg","webp"]).pick_file();
            }
            ui.checkbox(&mut r.crop,"允许居中裁剪").on_hover_text("仅在比例不符时使用。请复核位置，避免错位。");
            if let Some(path)=&r.downloaded {
                if ui.button("重新合成").clicked(){import=Some(path.clone());}
            }
            if ui.small_button("任务目录").clicked(){self.error=open_dir(&r.task.dir).err();}
        });
        ui.add(egui::Label::new(RichText::new(r.task.dir.display().to_string()).small().color(pal.text_muted))
            .truncate()).on_hover_text(r.task.dir.display().to_string());
        if let Some(path)=import {self.import(path);}
        else if app_mode && (send || resume.is_some()) {self.gemini_app(false,resume);}
        else if send || resume.is_some() {self.send(resume);}
    }

    fn show(&mut self,app:&mut App,ctx:&egui::Context) {
        self.poll(app,ctx);
        self.advance_queue(app,ctx);
        self.window=None;
        if !self.open {self.confirm=false;return;}
        let mut visible=true;
        let frame=ctx.screen_rect();
        let width=(frame.width()-60.).clamp(325.,470.);
        let height=(frame.height()-122.).clamp(250.,745.);
        let window=egui::Window::new("订阅修图").id(egui::Id::new("sub-edit-window"))
            .order(egui::Order::Foreground)
            .default_pos(egui::pos2(25.,57.)).default_size(Vec2::new(width,height)).min_width(306.)
            .resizable(false).collapsible(false).open(&mut visible).show(ctx,|ui|{
            let pal=theme::current(ctx);
            ui.spacing_mut().item_spacing.y=theme::GAP;
            egui::ScrollArea::vertical().max_height(height).auto_shrink([false,true]).show(ui,|ui|{
                self.queue_progress(ui);
                if let Some(job)=&mut self.job {
                    if let Some(rx)=&job.progress {
                        if let Some(label)=rx.try_iter().last(){job.title=label;}
                    }
                    ui.horizontal(|ui|{
                        ui.spinner();
                        ui.label(format!("{}  ·  {} 秒",job.title,job.started.elapsed().as_secs()));
                        if ui.button("停止等待").clicked(){job.cancel.store(true,Ordering::Relaxed);}
                    });
                        ui.weak("关闭面板后任务继续。停止等待无法撤回已发送的请求。");
                        if job.progress.is_some(){ui.weak("请保留自动打开的 Chrome 对话，等待回图。");}
                    return;
                }
                let label=format!("队列 {}",self.queue.len());
                let last_page=self.page;
                if !self.queue.active() && widgets::segmented_tabs(ui,&["单张修图","同人换装","参考库",&label],&mut self.page){
                    self.error=None;self.info.clear();self.confirm=false;
                    self.queue.dismiss_confirmation();
                    if self.page==2 {
                        self.library_return=if last_page==1{1}else{0};
                        self.library_kind=usize::from(last_page!=1 && self.series_kind()==Some(exchange::ReferenceKind::Background));
                    }
                }
                ui.add_space(3.);
                if self.page!=0 {
                    if let Some(err)=&self.error{ui.colored_label(pal.status_err,err);}
                    else if !self.info.is_empty(){ui.colored_label(pal.status_ok,&self.info);}
                    match self.page{
                        1=>self.poses_page(ui,app),
                        2=>self.library_page(ui,app),
                        _=>self.queue_ui(ui,app),
                    }
                    return;
                }
                let providers=[Provider::GeminiApp,Provider::ChatGpt,Provider::Antigravity];
                let mut provider=self.provider as usize;
                if widgets::segmented_tabs(ui,&["Gemini App","ChatGPT","Antigravity"],&mut provider) {
                    self.provider=providers[provider];
                    self.confirm=false;
                    self.info.clear();
                    self.error=None;
                }
                ui.horizontal(|ui|{
                    if self.provider==Provider::GeminiApp {
                        ui.label(RichText::new("Gemini 应用额度").color(pal.text_secondary));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                            if ui.small_button("检查连接").on_hover_text("打开一个新对话检查助手和登录状态，不发送照片").clicked(){self.gemini_app(true,None);}
                            if ui.small_button("安装助手").on_hover_text("首次使用需要在 Chrome 中加载一次扩展").clicked(){
                                match crate::gemini_app::setup() {
                                    Ok(folder)=>{
                                        self.error=open_dir(&folder).err();
                                        self.info="在 Chrome 扩展页开启开发者模式，点「加载已解压的扩展程序」，选择已打开的 LumaIsleChrome 文件夹。".into();
                                    }
                                    Err(e)=>self.error=Some(e),
                                }
                            }
                        });
                        return;
                    }
                    let google=self.provider==Provider::Antigravity;
                    ui.label(RichText::new(if google {"Antigravity 额度 · CLI"} else {"GPT Image · Magpie"}).color(pal.text_secondary));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                        if ui.small_button("检查连接").clicked(){
                            self.start("检查连接",move |_|{
                                (if google {crate::google_image::check()}else{crate::magpie_image::check()}).map(Done::Info)
                            });
                        }
                    });
                });
                if let Some(e)=&self.error {ui.colored_label(pal.status_err,e);}
                else if !self.info.is_empty(){ui.colored_label(pal.status_ok,&self.info);}
                #[cfg(windows)]
                if self.provider==Provider::Antigravity && self.job.is_none() {
                    ui.horizontal_wrapped(|ui|{
                        if ui.small_button("打开 Google 登录终端").on_hover_text("启动官方 agy，选择个人 Google 账号。此操作不传图。").clicked(){
                            match crate::google_image::sign_in(){
                                Ok(())=>{self.error=None;self.info="登录后点击检查连接，确认登录状态。".into();}
                                Err(e)=>self.error=Some(e),
                            }
                        }
                        ui.weak("超额用量建议设为 Never");
                    });
                }
                ui.separator();
                ui.add_enabled_ui(self.job.is_none(),|ui| {
                    if self.review.is_some(){self.review_controls(ui,app);}
                    else {self.compose(ui,app);}
                });
                ui.separator();
                ui.horizontal_wrapped(|ui|{
                    if self.can_continue_series() && self.job.is_none() &&
                        ui.add_enabled(app.visible_indices().len()>1,egui::Button::new("同组下一张"))
                            .on_hover_text("保留参考图和提示词，换到下一张并清空选区。当前合成图已另存，不会自动发图。").clicked(){
                        self.next_in_series(app);
                    }
                    if self.review.as_ref().is_some_and(|r|r.stamp.is_some()) && ui.button("返回调整").clicked() {
                        self.review=None;self.error=None;self.info.clear();self.confirm=false;
                    }
                    if self.review.is_some() && ui.button("新任务").clicked(){
                        self.review=None;self.error=None;self.info.clear();self.confirm=false;
                        self.scope=0;self.guide=None;self.prompt.clear();
                    }
                    if ui.button("打开已有任务…").on_hover_text("选择包含 upload 和 private 的任务目录").clicked(){
                        if let Some(dir)=rfd::FileDialog::new().pick_folder(){self.restore(&dir);}
                    }
                });
            });
        });
        if let Some(w)=window {self.window=Some(w.response.rect);}
        self.open &= visible;
        if !self.open {self.confirm=false;}
    }
}

pub(crate) fn attach_layer(app:&mut App,stamp:Stamp,path:PathBuf)->bool {
    if !stamp.matches(app) || !path.is_file(){return false;}
    app.edit_current("添加生成图层",false,|p|{
        if let Some(i)=stamp.index {
            // The saved base excludes the target layer's temporary edit.
            p.params.local_layers[i].enabled=false;
        }
        p.params.image_layers.push(ImageLayer{path,scale:100.,..Default::default()});
    })
}

fn last_id(folder:&Path)->Option<String>{
    let dir=folder.join("private");
    let path=std::fs::read_dir(dir).ok()?.filter_map(Result::ok)
        .filter(|e|e.file_name().to_str().is_some_and(|s|s.starts_with("magpie-id")&&s.ends_with(".txt")))
        .filter(|e|e.file_type().is_ok_and(|t|t.is_file())&&e.metadata().is_ok_and(|m|m.len()<=128))
        .max_by_key(|e|e.metadata().ok().and_then(|m|m.modified().ok()))?.path();
    let id=std::fs::read_to_string(path).ok()?;
    (id.starts_with("img_") && id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c,b'_'|b'-'))).then_some(id)
}

impl App {
    pub(crate) fn subscription_window(&mut self,ctx:&egui::Context){
        let mut desk=std::mem::take(&mut self.subscription);
        desk.show(self,ctx);
        self.subscription=desk;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::tests::app_with_two_photos;

    #[test]
    fn gemini_defaults_to_the_app_and_never_sends_a_cli_job() {
        let mut desk=Desk::default();
        assert_eq!(desk.provider, Provider::GeminiApp);
        // Keep a review present to exercise the provider guard. Empty inputs
        // also ensure a regression cannot send any real photos.
        desk.review=Some(Review {
            task:Task{dir:PathBuf::new(),prompt:String::new(),rect:[0,0,1,1],width:1,height:1,is_extend:false,reference:None,full:false},
            images:Arc::new(Vec::new()),previews:Vec::new(),stamp:None,
            output:None,downloaded:None,crop:false,conversation:None,refine:EdgeEditor::default(),warnings:vec![],
        });
        for name in ["Gemini","Gemini App","订阅修图"] {
            desk.open_panel("Antigravity");
            assert_eq!(desk.provider,Provider::Antigravity);
            desk.confirm=true;
            desk.open_panel(name);
            assert_eq!(desk.provider,Provider::GeminiApp);
            assert!(!desk.confirm);
            desk.send(None);
            assert!(!desk.busy());
        }
        desk.open_panel("ChatGPT");
        assert_eq!(desk.provider,Provider::ChatGpt);
    }

    #[test]
    fn attach_is_undoable_and_rejects_stale_edits_wrong_file_and_resolution() {
        let mut app=app_with_two_photos();
        let path=app.photos[1].path.clone();
        app.photos[0].params.local_layers.push(lumacore::local::LocalLayer{exposure:24.,..Default::default()});
        let stamp=Stamp::new(&app.photos[0],app.working_px,Some(0));
        app.current=1;
        assert!(!attach_layer(&mut app,stamp,path.clone()));
        app.current=0;
        app.working_px+=1;
        assert!(!attach_layer(&mut app,stamp,path.clone()));
        app.working_px-=1;
        assert!(attach_layer(&mut app,stamp,path.clone()));
        assert_eq!(app.photos[0].params.image_layers[0].scale,100.);
        assert!(!app.photos[0].params.local_layers[0].enabled);
        assert!(!attach_layer(&mut app,stamp,path));
        app.do_undo();
        assert!(app.photos[0].params.image_layers.is_empty());
        assert!(app.photos[0].params.local_layers[0].enabled);
        assert!(app.photos[1].params.image_layers.is_empty());
    }
}
