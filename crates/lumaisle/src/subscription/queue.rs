use super::{App,Desk,Done,Output,Preview,Provider,Review,Stamp,Task,exchange,open_dir};
use eframe::egui::{self,Vec2};
use sha2::{Digest,Sha256};
use std::io::Write;
use std::{fs,path::{Path,PathBuf},sync::{atomic::{AtomicBool,Ordering},mpsc},time::{Duration,Instant}};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Status { Draft, Ready, Running, Failed, Review, Done }

impl Status {
    fn label(self)->&'static str {
        match self {
            Self::Draft=>"待核对",Self::Ready=>"待发送",Self::Running=>"处理中",
            Self::Failed=>"已停止",Self::Review=>"需复核",Self::Done=>"已合成",
        }
    }
}

pub(super) struct Finished {
    raw:PathBuf,
    output:Output,
    warnings:Vec<String>,
}

impl Finished {
    fn record(&self,dir:&Path)->Result<(),String>{
        let file_name=|path:&Path|path.file_name().and_then(|name|name.to_str()).unwrap_or_default().to_owned();
        let data=serde_json::json!({"raw":file_name(&self.raw),"merged":file_name(&self.output.merged),
            "layer":self.output.layer.as_deref().map(file_name),"warnings":self.warnings});
        let mut writer=fs::File::create_new(dir.join("private/queue-result.json")).map_err(|err|err.to_string())?;
        writer.write_all(data.to_string().as_bytes()).map_err(|err|err.to_string())
    }

    fn restore(dir:&Path)->Option<Self>{
        let path=dir.join("private/queue-result.json");
        let meta=fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len()>16384{return None;}
        let data:serde_json::Value=serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        let resolve=|key:&str,prefix:&str|->Option<PathBuf>{
            let name=data[key].as_str()?;
            if name.contains(['/', '\\',':']) || !name.starts_with(prefix){return None;}
            let file=dir.join(name);
            let ext=file.extension()?.to_str()?;
            if !matches!(ext,"png"|"jpg"|"webp") || (key!="raw" && ext!="png") ||
                !fs::symlink_metadata(&file).ok()?.is_file(){return None;}
            Some(file)
        };
        let raw=resolve("raw","gemini-app")?;
        let merged=resolve("merged","merged")?;
        let layer=if data["layer"].is_null(){None}else{Some(resolve("layer","layer")?)};
        let warnings=serde_json::from_value(data["warnings"].clone()).ok()?;
        Some(Self{raw,output:Output{merged,layer},warnings})
    }
}

struct Entry {
    dir:PathBuf,
    stamp:Option<Stamp>,
    name:String,
    status:Status,
    digest:Option<[u8;32]>,
    crop:bool,
    note:String,
    finished:Option<Finished>,
}

#[derive(Default)]
pub(super) struct Queue {
    entries:Vec<Entry>,
    preview:Option<(usize,Review)>,
    current:Option<usize>,
    running:bool,
    confirm:bool,
    next_run:Option<Instant>,
}

fn fingerprint(task:&Task,images:&[Vec<u8>])->[u8;32] {
    let mut hash=Sha256::new();
    hash.update((task.prompt.len() as u64).to_le_bytes());
    hash.update(task.prompt.as_bytes());
    for image in images {
        hash.update((image.len() as u64).to_le_bytes());
        hash.update(image);
    }
    hash.finalize().into()
}

fn previously_sent(dir:&Path)->bool {
    dir.join("private/queue-sent").exists() || dir.join("private/queue-result.json").exists() ||
        crate::gemini_app::last_conversation(dir).is_some()
        || dir.join("gemini-app.png").exists() || dir.join("gemini-app.jpg").exists() || dir.join("gemini-app.webp").exists()
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::gui::tests::app_with_two_photos;

    struct Folder(PathBuf);
    impl Drop for Folder{
        fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}
    }
    fn fixture()->Folder{
        let name=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir=std::env::temp_dir().join(format!("lumaisle-batch-{}-{name}",std::process::id()));
        fs::create_dir(&dir).unwrap();
        Folder(dir)
    }
    fn prepare(folder:&Folder,prompt:&str)->Review{
        let app=app_with_two_photos();
        let task=exchange::prepare_full(&app.photos[1].path,&folder.0,
            &lumacore::batch::BatchOptions::default(),prompt,&AtomicBool::new(false)).unwrap();
        Review::new(task,None).unwrap()
    }
    fn finished(dir:&Path,warn:bool)->Finished{
        Finished{raw:dir.join("returned.png"),output:Output{merged:dir.join("merged.png"),layer:None},
            warnings:if warn{vec!["请复核".to_string()]}else{vec![]}}
    }

    #[test]
    #[ignore="requires a locally intercepted offline Chromium fixture"]
    fn offline_chrome_serial_queue(){
        let local=std::env::current_dir().unwrap();
        let mock=local.join("mock");
        for key in ["ProgramW6432","ProgramFiles","ProgramFiles(x86)","LOCALAPPDATA"] {
            assert_eq!(std::env::var_os(key).map(PathBuf::from),Some(mock.clone()));
        }
        assert!(mock.join("Google/Chrome/Application/chrome.exe").is_file());
        assert!(local.join("offline-queue-fixture").is_file());
        let mut app=app_with_two_photos();
        let mut desk=Desk::default();
        let ctx=egui::Context::default();
        for number in 1..=4 {
            let task=exchange::load(&local.join(format!("task-{number}"))).unwrap();
            let review=Review::new(task,None).unwrap();
            let index=desk.queue.add(review.task.dir.clone(),None,format!("local {number}")).unwrap();
            desk.queue.approve(index,&review).unwrap();
        }
        desk.queue.running=true;
        let start=Instant::now();
        while desk.queue.active() && start.elapsed()<Duration::from_secs(100) {
            desk.poll(&mut app,&ctx);
            desk.advance_queue(&app,&ctx);
            std::thread::sleep(Duration::from_millis(60));
        }
        let states:Vec<_>=desk.queue.entries.iter().map(|item|item.status).collect();
        for entry in &desk.queue.entries {println!("{:?} {}",entry.status,entry.note);}
        assert_eq!(states,[Status::Done,Status::Done,Status::Failed,Status::Ready]);
        assert!(!desk.queue.active());
        assert!(desk.queue.entries[0..2].iter().all(|item|item.finished.as_ref().is_some_and(|done|done.output.merged.is_file())));
        assert!(!previously_sent(&local.join("task-4")));
    }

    #[test]
    fn restored_outputs_never_reenter_the_send_list(){
        let folder=fixture();
        let review=prepare(&folder,"已完成");
        let dir=&review.task.dir;
        let raw=dir.join("gemini-app.png");
        let merged=dir.join("merged.png");
        for path in [&raw,&merged]{fs::write(path,&review.images[0]).unwrap();}
        let result=Finished{raw,output:Output{merged,layer:None},warnings:vec!["检查边缘".into()]};
        result.record(dir).unwrap();
        let mut queue=Queue::default();
        queue.restore_folder(&folder.0).unwrap();
        assert_eq!(queue.entries[0].status,Status::Review);
        assert_eq!(queue.ready_count(),0);
        assert_eq!(queue.entries[0].finished.as_ref().unwrap().output.merged,result.output.merged);
        fs::write(dir.join("private/queue-result.json"),br#"{"merged":"merged/../private/base.png","raw":"gemini-app.png","warnings":[]}"#).unwrap();
        assert!(Finished::restore(dir).is_none());
    }

    #[test]
    fn draft_review_duplicate_and_restart_never_send_implicitly(){
        let folder=fixture();
        let first=prepare(&folder,"第一组");
        let duplicate=prepare(&folder,"第一组");
        let mut queue=Queue::default();
        let index=queue.add(first.task.dir.clone(),None,"first".into()).unwrap();
        assert_eq!(queue.ready_count(),0);
        assert!(queue.add(first.task.dir.clone(),None,String::new()).is_err());
        queue.approve(index,&first).unwrap();
        let another=queue.add(duplicate.task.dir.clone(),None,"copy".into()).unwrap();
        assert!(queue.approve(another,&duplicate).is_err());
        assert_eq!(queue.ready_count(),1);
        assert!(!queue.active());
        fs::write(first.task.dir.join("private/queue-sent"),b"").unwrap();
        let mut reloaded=Queue::default();
        assert_eq!(reloaded.restore_folder(&folder.0).unwrap(),2);
        assert_eq!(reloaded.ready_count(),0);
        assert!(!reloaded.active() && reloaded.entries.iter().any(|item|item.status==Status::Failed));
        assert!(execute(&first.task.dir,queue.entries[index].digest,false,None,&AtomicBool::new(false),|_|{})
            .err().unwrap().contains("提交记录"));
        assert!(execute(&duplicate.task.dir,Some([0;32]),false,None,&AtomicBool::new(false),|_|{})
            .err().unwrap().contains("已更改"));
    }

    #[test]
    fn pauses_on_failure_review_or_user_stop_and_skips_updated_photos(){
        let folder=fixture();
        let mut desk=Desk::default();
        let mut app=app_with_two_photos();
        for index in 0..3 {
            let review=prepare(&folder,&format!("单独修图 {index}"));
            let stamp=Stamp::new(&app.photos[0],app.working_px,None);
            desk.queue.add(review.task.dir.clone(),Some(stamp),index.to_string()).unwrap();
            desk.queue.approve(index,&review).unwrap();
        }
        desk.queue.running=true;
        desk.queue.current=Some(0);
        desk.queue.complete(Ok(finished(&folder.0,false)));
        assert!(desk.queue.active() && desk.queue.next_run.is_some());
        desk.queue.current=Some(1);
        desk.queue.complete(Ok(finished(&folder.0,true)));
        assert!(!desk.queue.active() && desk.queue.entries[1].status==Status::Review);
        assert_eq!(desk.queue.ready_count(),1);
        desk.queue.running=true;
        app.photos[0].mark_recipe_dirty();
        desk.advance_queue(&app,&egui::Context::default());
        assert!(!desk.busy() && desk.queue.entries[2].status==Status::Failed);
        desk.queue.current=Some(1);
        desk.queue.running=true;
        desk.queue.pause();
        desk.queue.complete(Err("停止".into()));
        assert!(!desk.busy());
    }
}

fn validate_stamp(app:&App,stamp:Option<Stamp>)->Result<(),String> {
    if let Some(stamp)=stamp{
        let photo=app.photos.iter().find(|photo|photo.id==stamp.photo).ok_or("源照片已移出，请重新准备。")?;
        if Stamp::new(photo,app.working_px,stamp.index)!=stamp {
            return Err("照片或工作尺寸已更改，请重新准备任务。".into());
        }
    }
    Ok(())
}

impl Queue {
    pub fn len(&self)->usize{self.entries.len()}
    pub fn current_task(&self)->bool{self.current.is_some()}
    pub fn dismiss_confirmation(&mut self){self.confirm=false;}
    pub fn restore_folder(&mut self,parent:&Path)->Result<usize,String>{
        let mut paths:Vec<_>=fs::read_dir(parent).map_err(|err|err.to_string())?.flatten()
            .filter(|entry|entry.file_type().is_ok_and(|kind|kind.is_dir()) &&
                entry.file_name().to_string_lossy().starts_with("Lumaisle-"))
            .map(|entry|entry.path()).collect();
        paths.sort();
        let before=self.len();
        for dir in paths {
            let name=dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let _=self.add(dir,None,name);
        }
        if self.len()==before{return Err("该目录没有可新增的光屿任务。".into());}
        Ok(self.len()-before)
    }
    pub fn active(&self)->bool{self.current.is_some() || self.running}
    pub fn pause(&mut self){self.running=false;self.confirm=false;self.next_run=None;}
    fn ready_count(&self)->usize{
        self.entries.iter().filter(|item|item.status==Status::Ready).count()
    }
    pub fn add(&mut self,path:PathBuf,stamp:Option<Stamp>,name:String)->Result<usize,String>{
        if self.active() || self.preview.is_some(){return Err("请先返回队列并暂停处理。".into());}
        let task=exchange::load(&path)?;
        if self.entries.iter().any(|entry|entry.dir==task.dir){return Err("这份任务已经在队列中。".into());}
        let sent=previously_sent(&task.dir);
        let already_saved=sent && task.dir.join("merged.png").is_file();
        let mut entry=Entry{
            dir:task.dir,stamp,name,status:if sent{Status::Failed}else{Status::Draft},
            note:if already_saved{"已有本地成片，请打开目录查看。".into()}
                else if sent{"已有提交记录。请取回原对话，或查看任务目录。".into()}else{String::new()},
            digest:None,crop:false,finished:None
        };
        if let Some(output)=Finished::restore(&entry.dir){
            entry.note=output.warnings.join("　");
            entry.status=if output.warnings.is_empty(){Status::Done}else{Status::Review};
            entry.finished=Some(output);
        }
        self.entries.push(entry);
        self.confirm=false;
        Ok(self.entries.len()-1)
    }
    fn approve(&mut self,index:usize,review:&Review)->Result<(),String>{
        let digest=fingerprint(&review.task,&review.images);
        if self.entries.iter().enumerate().any(|(other,entry)|other!=index && entry.digest==Some(digest)) {
            return Err("相同图片、蒙版和提示词已经在队列中，请核对重复任务。".into());
        }
        let entry=self.entries.get_mut(index).ok_or("已移出队列")?;
        if entry.dir!=review.task.dir || !matches!(entry.status,Status::Draft|Status::Failed|Status::Ready)
            || previously_sent(&entry.dir) {return Err("该任务已有提交记录或已变更，请先检查。".into());}
        entry.digest=Some(digest);
        entry.crop=review.crop;
        entry.status=Status::Ready;
        entry.note.clear();
        self.confirm=false;
        Ok(())
    }
    pub fn checked(&mut self,index:usize,review:Review){
        if self.entries.get(index).is_some_and(|entry|entry.dir==review.task.dir){
            self.preview=Some((index,review));
        }
    }
    pub fn complete(&mut self,result:Result<Finished,String>){
        let Some(index)=self.current.take() else{return};
        let item=&mut self.entries[index];
        match result{
            Ok(done)=>{
                item.note=done.warnings.join("　");
                item.status=if done.warnings.is_empty(){Status::Done}else{Status::Review};
                item.finished=Some(done);
            }
            Err(err)=>{item.note=err;item.status=Status::Failed;}
        }
        if item.status!=Status::Done || self.ready_count()==0{
            self.pause();
        }else if self.running{
            self.next_run=Some(Instant::now()+Duration::from_secs(2));
        }
    }
}

fn execute(dir:&Path,approved:Option<[u8;32]>,crop:bool,resume:Option<String>,
           cancel:&AtomicBool,progress:impl Fn(&'static str)+Copy)->Result<Finished,String>{
    if cancel.load(Ordering::Relaxed){return Err("队列已停止".into());}
    let task=exchange::load(dir)?;
    let raw=if let Some(id)=resume{
        crate::gemini_app::recover(&task,&id,cancel,progress)?
    }else{
        let images=exchange::uploads(&task)?;
        if approved!=Some(fingerprint(&task,&images)){
            return Err("附件或提示词已更改，未发送。请重新核对。".into());
        }
        if previously_sent(dir){return Err("已有提交记录，请取回原对话。".into());}
        let marker=dir.join("private/queue-sent");
        let mut attempted=false;
        let path=crate::gemini_app::run_queued(&task,&images,cancel,progress,||{
            fs::File::create_new(&marker).map_err(|_|"无法锁定任务或已提交，已停止发送。".to_string())?;
            attempted=true;
            Ok(())
        });
        match path {
            Ok(path)=>path,
            Err(err) if attempted && !err.contains("不会自动重发")=>return Err(format!("{err} 请检查原对话，队列不会重发。")),
            Err(err)=>return Err(err),
        }
    };
    progress("正在检查生成结果");
    let warnings=lumacore::studio::quality::inspect(&task,&raw,cancel)?;
    progress("正在合成回图");
    let settings=exchange::Refine{center_crop:crop,..Default::default()};
    let output=exchange::finish_refined(&task,&raw,&settings,cancel)?;
    let mut result=Finished{raw,output,warnings};
    if let Err(err)=result.record(dir){
        result.warnings.push(format!("成片已保存，队列记录写入失败。{err}"));
    }
    Ok(result)
}

impl Desk {
    pub(super) fn add_current(&mut self,app:&App){
        let Some(review)=self.review.as_ref() else{return};
        let name=review.stamp.and_then(|stamp|app.photos.iter().find(|p|p.id==stamp.photo))
            .and_then(|p|p.path.file_name()).or_else(||review.task.dir.file_name())
            .unwrap_or_default().to_string_lossy().into_owned();
        let added=validate_stamp(app,review.stamp).and_then(|_|self.queue.add(review.task.dir.clone(),review.stamp,name));
        match added {
            Ok(index)=>{
                if let Err(err)=self.queue.approve(index,review){
                    self.queue.entries.remove(index);
                    self.error=Some(err);
                    return;
                }
                self.info=if self.series_kind().is_some() && self.style.is_some() {
                    "已加入队列。可点「同组下一张」继续准备。".into()
                }else{"已加入队列，点「生成队列」核对并开始。".into()};
                self.error=None;
                self.review=None;
            }
            Err(err)=>self.error=Some(err),
        }
    }

    pub(super) fn advance_queue(&mut self,app:&App,ctx:&egui::Context){
        if !self.queue.running || self.job.is_some(){return;}
        if let Some(time)=self.queue.next_run{
            if time>Instant::now(){ctx.request_repaint_after(time.saturating_duration_since(Instant::now()));return;}
        }
        self.queue.next_run=None;
        if let Some(index)=self.queue.entries.iter().position(|item|item.status==Status::Ready){
            self.start_entry(app,index,false);
        }else{self.queue.pause();}
    }

    fn start_entry(&mut self,app:&App,index:usize,recover:bool){
        if self.job.is_some() || self.queue.current.is_some(){return;}
        let item=&mut self.queue.entries[index];
        if !recover && item.status!=Status::Ready{return;}
        if !recover {
            if let Err(err)=validate_stamp(app,item.stamp){
                item.status=Status::Failed;
                item.note=err;
                self.queue.pause();
                return;
            }
        }
        let resume=if recover{
            let Some(id)=crate::gemini_app::last_conversation(&item.dir) else{
                self.error=Some("没有保存原对话编号。请查看网页，光屿不会自动重发。".into());return;
            };
            Some(id)
        }else{None};
        let (dir,digest,crop)=(item.dir.clone(),item.digest,item.crop);
        item.status=Status::Running;
        self.queue.current=Some(index);
        self.queue.confirm=false;
        let (tx,rx)=mpsc::channel();
        self.start("连接 Gemini App",move |flag|{
            execute(&dir,digest,crop,resume,flag,|label|{let _=tx.send(label);}).map(Done::Queued)
        });
        if let Some(job)=&mut self.job{job.progress=Some(rx);}
    }

    pub(super) fn queue_progress(&mut self,ui:&mut egui::Ui){
        if let Some(index)=self.queue.current {
            let item=&self.queue.entries[index];
            ui.strong(format!("队列 {}/{}  ·  {}",index+1,self.queue.len(),item.name));
            if self.queue.running{
                if ui.button("本张完成后暂停").clicked(){self.queue.pause();}
            }else{ui.weak("本张结束后停止。");}
        }
    }

    fn preview_row(&mut self,index:usize){
        let item=&self.queue.entries[index];
        let (dir,stamp,crop)=(item.dir.clone(),item.stamp,item.crop);
        let files=item.finished.as_ref().map(|done|(done.raw.clone(),done.output.merged.clone(),done.output.layer.clone(),done.warnings.clone()));
        self.queue.confirm=false;
        self.start("读取任务",move|_|{
            let mut review=Review::new(exchange::load(&dir)?,stamp)?;
            review.crop=crop;
            if let Some((raw,merged,layer,warnings))=files{
                let image=lumacore::io::load(&merged)?;
                review.output=Some((Output{merged,layer},Preview::with_limit(image.img,2048)));
                review.downloaded=Some(raw);
                review.warnings=warnings;
            }
            Ok(Done::QueuePreview(index,review))
        });
    }

    pub(super) fn queue_ui(&mut self,ui:&mut egui::Ui,app:&mut App){
        if self.queue.running {
            ui.label("上一张已完成，准备处理下一张。");
            if ui.button("暂停队列").clicked(){self.queue.pause();}
            return;
        }
        if let Some((index,mut review))=self.queue.preview.take(){
            ui.strong(format!("第 {} 张 · {}",index+1,self.queue.entries[index].name));
            if review.output.is_some(){
                if let Some(stamp)=review.stamp{
                    if let Some(photo)=app.photos.iter().position(|photo|photo.id==stamp.photo){
                        if photo!=app.current{app.switch_to(photo,Some(app.current));}
                    }
                }
                self.review=Some(review);
                self.page=0;
                self.provider=Provider::GeminiApp;
                ui.ctx().request_repaint();
                return;
            }
            let width=ui.available_width();
            let cols=review.previews.len();
            let size=(width-(cols-1) as f32*6.)/cols as f32;
            ui.horizontal_top(|ui|{
                ui.spacing_mut().item_spacing.x=6.;
                for (order,preview) in review.previews.iter_mut().enumerate(){
                    ui.allocate_ui_with_layout(Vec2::new(size,153.),egui::Layout::top_down(egui::Align::Center),|ui|{
                        preview.draw(ui,["图 1 · 原图","图 2 · 蒙版","图 3 · 参考"][order],size,132.);
                    });
                }
            });
            ui.label(&review.task.prompt);
            let mut keep=true;
            ui.horizontal_wrapped(|ui|{
                if ui.button("返回队列").clicked(){keep=false;}
                if ui.button("核对通过，加入待发送").clicked(){
                    match validate_stamp(app,review.stamp).and_then(|_|self.queue.approve(index,&review)){
                        Ok(())=>{keep=false;self.error=None;}
                        Err(err)=>self.error=Some(err),
                    }
                }
            });
            if keep{self.queue.preview=Some((index,review));}
            return;
        }
        let ready=self.queue.ready_count();
        let done=self.queue.entries.iter().filter(|e|e.status==Status::Done).count();
        ui.horizontal_wrapped(|ui|{
            ui.strong(format!("{} 张 · 待发送 {ready} · 已合成 {done}",self.queue.len()));
            if ui.small_button("恢复工作目录…").clicked(){
                if let Some(parent)=rfd::FileDialog::new().set_title("选择保存多张任务的工作目录").pick_folder(){
                    match self.queue.restore_folder(&parent){
                        Ok(count)=>{self.error=None;self.info=format!("已读取 {count} 项。仅恢复本地任务，未发送。");}
                        Err(err)=>self.error=Some(err),
                    }
                }
            }
            if ui.small_button("添加任务目录…").clicked(){
                if let Some(dirs)=rfd::FileDialog::new().set_title("选择之前准备的任务目录，可多选").pick_folders(){
                    for dir in dirs{
                        let name=dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        if let Err(err)=self.queue.add(dir,None,name){self.error=Some(err);}
                    }
                }
            }
        });
        if self.queue.entries.is_empty(){
            ui.weak("在单张预览点「加入队列」，或通过「同人换装」为多张照片准备选区。");
            return;
        }
        ui.weak("仅通过 Gemini App 逐张生成。失败或回图异常时暂停，不自动重发。");
        if self.queue.confirm{
            ui.colored_label(crate::theme::current(ui.ctx()).status_warn,format!("将按顺序发送 {ready} 组已核对的照片、蒙版、可选参考图和提示词，消耗 Gemini 应用额度。"));
            ui.horizontal(|ui|{
                if ui.button("返回").clicked(){self.queue.confirm=false;}
                if ui.button(format!("确认发送 {ready} 组")).clicked(){
                    self.queue.confirm=false;
                    self.queue.running=true;
                    ui.ctx().request_repaint();
                }
            });
            return;
        }
        if ui.add_enabled(ready>0,egui::Button::new(format!("开始生成 · {ready} 张"))
            .min_size(Vec2::new(ui.available_width(),32.))).clicked(){self.queue.confirm=true;}
        let mut action=None;
        for (index,item) in self.queue.entries.iter().enumerate(){
            ui.separator();
            ui.horizontal(|ui|{
                ui.strong(format!("{:02}　{}",index+1,item.status.label()));
                ui.add(egui::Label::new(item.name.as_str()).truncate()).on_hover_text(item.dir.display().to_string());
            });
            if !item.note.is_empty(){ui.colored_label(crate::theme::current(ui.ctx()).status_warn,&item.note);}
            ui.horizontal_wrapped(|ui|{
                if ui.small_button(if item.finished.is_some(){"查看成片"}else{"核对附件"}).clicked(){action=Some((index,"review"));}
                if item.status==Status::Ready && ui.small_button("暂不发送").clicked(){action=Some((index,"hold"));}
                if item.status==Status::Failed && ui.small_button("取回原对话").clicked(){action=Some((index,"recover"));}
                if ui.small_button("目录").clicked(){action=Some((index,"folder"));}
                if ui.small_button("移出").on_hover_text("保留本地文件").clicked(){action=Some((index,"remove"));}
            });
        }
        match action{
            Some((index,"review"))=>self.preview_row(index),
            Some((index,"recover"))=>self.start_entry(app,index,true),
            Some((index,"hold"))=>{self.queue.entries[index].status=Status::Draft;}
            Some((index,"folder"))=>self.error=open_dir(&self.queue.entries[index].dir).err(),
            Some((index,"remove"))=>{self.queue.entries.remove(index);}
            _=>{}
        }
    }
}
