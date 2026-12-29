//! Apply a single person's edits only after the user reviews target thumbnails.
use std::sync::{Arc,mpsc};
use eframe::egui;
use lumacore::{crop::Crop,face_match::{Candidate,Search},image::ImageF,people::FaceEdit};
use crate::{gui::{App,Photo},preview::{PhotoId,PreviewFrame}};

#[derive(Clone,Copy,PartialEq)]
struct Stamp(PhotoId,u64,u64,u64);
fn stamp(p:&Photo)->Stamp {Stamp(p.id,p.source_rev,p.crop_rev,p.recipe_gen)}

struct Entry {
    stamp:Stamp,
    name:String,
    candidate:Candidate,
    preview:egui::ColorImage,
    texture:Option<egui::TextureHandle>,
    checked:bool,
    replaces:bool,
}

pub(crate) struct SyncReview {
    original:Stamp,
    edit:FaceEdit,
    rx:mpsc::Receiver<Result<(Option<Entry>,usize),String>>,
    skipped:usize,
    entries:Vec<Entry>,
    total:usize,
    done:usize,
    failure:Option<String>,
}

fn cropped(base:Arc<ImageF>,crop:Crop,space:lumacore::io::ColorSpace)->Result<Arc<ImageF>,String>{
    let mut img=if crop.is_identity(){base}else{Arc::new(crop.apply(&base))};
    if space!=lumacore::io::ColorSpace::Srgb{
        lumacore::working_rgb::convert(Arc::make_mut(&mut img),space,lumacore::io::ColorSpace::Srgb)?;
    }
    Ok(img)
}

fn thumbnail(img:&ImageF,bbox:[f32;4])->egui::ColorImage{
    let [x,y,w,h]=bbox;
    let side=(1.24*(w*img.w as f32).max(h*img.h as f32)).ceil() as usize;
    let side=side.max(1).min(img.w).min(img.h);
    let start=|pos:f32,n:usize| ((pos*n as f32-side as f32*0.5) as usize).min(n-side);
    let pic=img.crop(start(x+w*0.5,img.w),start(y+h*0.5,img.h),side,side).fit_within(88);
    PreviewFrame::from_image_f(&pic).into_color_image()
}

fn apply_to(photo:&mut Photo, expected:Stamp, bbox:[f32;4], edit:&FaceEdit)->bool {
    if stamp(photo)!=expected { return false; }
    let mut next=edit.clone();
    next.bbox=bbox;
    next.frame=photo.crop;
    next.paused=false;
    let existing=photo.liquify.faces.iter().position(|f|f.matches(bbox));
    // Occluders move independently of their subject. Preserve the destination
    // brush, never transfer the source hand, microphone or glasses outline.
    next.shield=existing.map(|i|photo.liquify.faces[i].shield.clone()).unwrap_or_default();
    if existing.is_some_and(|i|photo.liquify.faces[i]==next){return false;}
    photo.history.push(photo.snapshot("同人同步"));
    if let Some(i)=existing {photo.liquify.faces[i]=next;} else {photo.liquify.faces.push(next);}
    photo.mark_recipe_dirty();
    true
}

impl App {
    pub(crate) fn start_face_sync(&mut self, edit:FaceEdit){
        let Some(src)=self.photo() else {return};
        if !edit.active() || self.face_sync.is_some() {return;}
        let original=stamp(src);
        let (base,frame,space)=(src.base.clone(),src.crop,src.developed.working_space);
        let targets:Vec<_>=self.visible_indices().into_iter().filter(|&i|i!=self.current).map(|i|{
            let p=&self.photos[i];
            (stamp(p),p.path.file_name().unwrap_or_default().to_string_lossy().to_string(),p.base.clone(),p.crop,p.developed.working_space)
        }).collect();
        if targets.is_empty(){self.note("没有其他可见照片，请调整选片筛选条件".into());return;}
        let total=targets.len();
        let (tx,rx)=mpsc::channel();
        let reference=edit.clone();
        std::thread::spawn(move||{
            let model=match cropped(base,frame,space).and_then(|img|Search::start(&img,&reference)){
                Ok(s)=>s,Err(e)=>{let _=tx.send(Err(e));return;}
            };
            for (stamp,name,base,crop,space) in targets{
                let img=match cropped(base,crop,space){
                    Ok(img)=>img,Err(e)=>{let _=tx.send(Err(e));return;}
                };
                let hit=model.compare(&img).map(|(candidate,skipped)|(candidate.map(|c| Entry{
                    stamp,name,preview:thumbnail(&img,c.bbox),texture:None,
                    candidate:c,checked:false,replaces:false,
                }),skipped));
                let failed=hit.is_err();
                if tx.send(hit).is_err() || failed {break;}
            }
        });
        self.face_sync=Some(SyncReview{original,edit,rx,total,entries:Vec::new(),done:0,failure:None,skipped:0});
    }

    pub(crate) fn face_sync_dialog(&mut self,ctx:&egui::Context){
        let Some(mut review)=self.face_sync.take() else{return};
        while review.done<review.total && review.failure.is_none() {
            match review.rx.try_recv(){
                Ok(Ok((hit,skipped)))=>{
                    review.done+=1;
                    review.skipped+=skipped;
                    if let Some(mut hit)=hit {
                        hit.replaces=self.photos.iter().find(|p|p.id==hit.stamp.0)
                            .is_some_and(|p|p.liquify.faces.iter().any(|f|f.matches(hit.candidate.bbox)));
                        review.entries.push(hit);
                    }
                }
                Ok(Err(e))=>review.failure=Some(e),
                Err(mpsc::TryRecvError::Empty)=>break,
                Err(mpsc::TryRecvError::Disconnected)=>review.failure=Some("本地人脸匹配已中断".into()),
            }
        }
        let mut apply=false;
        let mut cancel=false;
        let pending=review.failure.is_none() && review.done<review.total;
        if pending {ctx.request_repaint_after(std::time::Duration::from_millis(80));}
        let modal=egui::Modal::new(egui::Id::new("sync-person")).show(ctx,|ui|{
            ui.set_width(470_f32.min(ctx.screen_rect().width()-56.));
            ui.heading("同人同步");
            ui.weak("本机匹配其他可见照片。请逐张核对，只替换勾选人物的分人精修参数。");
            if review.skipped>0 {ui.weak(format!("跳过 {} 张过小的人脸",review.skipped));}
            ui.add_space(6.);
            if let Some(err)=&review.failure {ui.colored_label(crate::theme::current(ctx).status_err,err);}
            else if pending {ui.add(egui::ProgressBar::new(review.done as f32/review.total as f32)
                .text(format!("正在匹配  {} / {}",review.done,review.total)));}
            else if review.entries.is_empty(){ui.label("未找到相似度足够的人脸，未更改照片。");}
            else{
                ui.weak(format!("共检查 {} 张照片 · {} 张候选",review.total,review.entries.len()));
                egui::ScrollArea::vertical().max_height((ctx.screen_rect().height()*0.5).min(380.))
                    .show_rows(ui,58.,review.entries.len(),|ui,range|{
                    for i in range{
                        let row=&mut review.entries[i];
                        ui.push_id(row.stamp.0.0,|ui|ui.horizontal(|ui|{
                            let tex=row.texture.get_or_insert_with(||ctx.load_texture("face-sync",row.preview.clone(),egui::TextureOptions::LINEAR));
                            ui.checkbox(&mut row.checked,"");
                            ui.image((tex.id(),egui::vec2(50.,50.)));
                            ui.vertical(|ui|{
                                ui.add(egui::Label::new(&row.name).truncate());
                                let label=if row.candidate.ambiguous {" · 低置信度，请仔细核对"}else{""};
                                let existing=if row.replaces {" · 将替换已有设置"}else{""};
                                ui.weak(format!("相似度 {:.2}{label}{existing}",row.candidate.similarity));
                            });
                        }));
                    }
                });
            }
            let n=review.entries.iter().filter(|e|e.checked).count();
            ui.separator();
            ui.horizontal(|ui|{
                cancel=ui.button("取消").clicked();
                apply=ui.add_enabled(n>0&&!pending&&review.failure.is_none(),
                    egui::Button::new(format!("应用到 {n} 张"))).clicked();
            });
        });
        if cancel||modal.should_close(){return;}
        if !apply{self.face_sync=Some(review);return;}
        if !self.photos.iter().any(|p|stamp(p)==review.original){
            self.note("来源照片已改变，请重新匹配".into());return;
        }
        let mut changed=0;
        for e in review.entries.iter().filter(|e|e.checked) {
            if let Some(p)=self.photos.iter_mut().find(|p|p.id==e.stamp.0) {
                if apply_to(p,e.stamp,e.candidate.bbox,&review.edit){changed+=1;}
            }
        }
        if changed>0{self.mark_autosave_dirty();}
        self.note(format!("已同步 {changed} 张照片，跳过内容未变或已重新编辑的照片"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::prepare_photo;
    #[test]
    fn attaching_to_target_keeps_other_people_and_refuses_stale_pixels(){
        let src=Arc::new(lumacore::io::Source{img:ImageF::new(120,90),orientation:1,exif_segment:None,format:None});
        let mut p=Photo::from_loaded(PhotoId(41),prepare_photo("candidate.jpg".into(),src)).0;
        let shield=lumacore::local::BrushStroke{radius:3.,feather:10.,erase:false,points:vec![[10.,10.]]};
        let original=FaceEdit{bbox:[0.12,0.23,0.11,0.28],redness:47.,shield:vec![shield.clone()],..Default::default()};
        let target=[0.68,0.35,0.17,0.23];
        p.liquify.faces.push(original.clone());
        let before=stamp(&p);
        assert!(apply_to(&mut p,before,target,&original));
        assert_eq!(p.liquify.faces.len(),2);
        assert_eq!(p.liquify.faces[0],original);
        assert_eq!(p.liquify.faces[1].bbox,target);
        assert!(p.liquify.faces[1].shield.is_empty());
        let dest=lumacore::local::BrushStroke{points:vec![[71.,52.]],..shield};
        p.liquify.faces[1].shield.push(dest.clone());
        let mut next=original.clone(); next.redness=80.;
        assert!(!apply_to(&mut p,before,target,&next));
        let now=stamp(&p);
        assert!(apply_to(&mut p,now,target,&next));
        assert_eq!(p.liquify.faces.len(),2);
        assert_eq!(p.liquify.faces[1].redness,80.);
        assert_eq!(p.liquify.faces[1].shield,vec![dest]);
        assert_eq!(p.liquify.faces[0].redness,47.);
    }
}
