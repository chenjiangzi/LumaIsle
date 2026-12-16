use super::{App,Stamp,Style};
use eframe::egui;
use std::path::PathBuf;

type Prepared = (PathBuf,Stamp,String);

#[cfg(not(feature="ort"))]
#[derive(Default)]
pub(super) struct Poses;

#[cfg(not(feature="ort"))]
impl Poses {
    pub(super) fn ui(&mut self,ui:&mut egui::Ui,_app:&mut App,_style:Option<&Style>,_prompt:&str)->Option<Vec<Prepared>>{
        ui.weak("同人多姿势换装需要启用人脸识别模型。");
        None
    }
    pub(super) fn stop(&mut self){}
}

#[cfg(feature="ort")]
pub(super) use enabled::Poses;

#[cfg(feature="ort")]
mod enabled {
    use super::{App,Prepared,Stamp,Style,egui};
    use crate::{preview::{PhotoId,PreviewFrame},theme};
    use lumacore::{
        crop::Crop,face,face_match::{Candidate,Search},image::ImageF,local::{LocalLayer,Shape},
        people::FaceEdit,studio::{Target,exchange::{self,ReferenceKind}},
    };
    use std::{path::PathBuf,sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}},time::Duration};

    struct Picture {
        image:egui::ColorImage,
        texture:Option<egui::TextureHandle>,
    }

    impl Picture {
        fn new(image:&ImageF,edge:usize)->Self{
            Self{image:PreviewFrame::from_image_f(&image.fit_within(edge)).into_color_image(),texture:None}
        }

        fn face(image:&ImageF,[left,top,width,height]:[f32;4])->Self{
            let side=(1.35*(width*image.w as f32).max(height*image.h as f32)).ceil() as usize;
            let side=side.clamp(1,image.w.min(image.h));
            let start=|center:f32,size:usize| ((center*size as f32-side as f32*0.5) as usize).min(size-side);
            Self::new(&image.crop(start(left+width*0.5,image.w),start(top+height*0.5,image.h),side,side),88)
        }

        fn draw(&mut self,ui:&mut egui::Ui,space:egui::Vec2)->egui::Response{
            let tex=self.texture.get_or_insert_with(||ui.ctx().load_texture("pose-photo",self.image.clone(),egui::TextureOptions::LINEAR));
            let size=tex.size_vec2();
            let fit=(space.x/size.x).min(space.y/size.y);
            ui.add(egui::Image::new((tex.id(),size*fit)).sense(egui::Sense::click()))
        }
    }

    struct Match {
        stamp:Stamp,
        name:String,
        person:Candidate,
        face:Picture,
        group:Option<Picture>,
        seed:Option<[f32;2]>,
        checked:bool,
    }

    fn clothing(group:bool,seed:Option<[f32;2]>)->Option<LocalLayer>{
        if group && seed.is_none(){return None;}
        Some(LocalLayer {
            shape:Shape::Clothes,edge_feather:4.,
            include_points:seed.into_iter().collect(),..Default::default()
        })
    }

    fn matching_index(app:&App,stamp:Stamp)->Option<usize>{
        app.photos.iter().position(|photo|photo.id==stamp.photo &&
            stamp==Stamp::new(photo,app.working_px,None))
    }

    impl Match {
        fn row(&mut self,ui:&mut egui::Ui,stale:bool,expanded:&mut Option<PhotoId>){
            let group=self.group.is_some();
            let eligible=!stale && (!group || self.seed.is_some());
            if !eligible {self.checked=false;}
            ui.horizontal(|ui|{
                ui.add_enabled(eligible,egui::Checkbox::new(&mut self.checked,""));
                self.face.draw(ui,egui::vec2(48.,48.));
                ui.vertical(|ui|{
                    ui.add(egui::Label::new(&self.name).truncate()).on_hover_text(&self.name);
                    let label=if stale{"照片已变化，请重新匹配"}else if group{"合照"}else{"单脸 · 全部衣服"};
                    ui.horizontal_wrapped(|ui|{
                        ui.small(format!("{} · 相似度 {:.2}",label,self.person.similarity));
                        if self.person.ambiguous{ui.colored_label(theme::current(ui.ctx()).status_warn,"请复核");}
                        if !stale && group {
                            let open=*expanded==Some(self.stamp.photo);
                            let title=if open{"收起"}else if self.seed.is_some(){"重选衣服"}else{"点选衣服"};
                            if ui.small_button(title).clicked(){
                                *expanded=if open{None}else{Some(self.stamp.photo)};
                            }
                        }
                    });
                });
            });
            if stale || *expanded!=Some(self.stamp.photo){return;}
            let Some(scene)=self.group.as_mut() else{return};
            ui.small("蓝框是匹配到的人脸，请点选此人的衣服内部，再勾选照片。");
            let response=scene.draw(ui,egui::vec2(ui.available_width(),224.));
            let frame=response.rect;
            let [left,top,width,height]=self.person.bbox;
            let face=egui::Rect::from_min_size(frame.min+frame.size()*egui::vec2(left,top),
                frame.size()*egui::vec2(width,height));
            let painter=ui.painter().with_clip_rect(frame.intersect(ui.clip_rect()));
            painter.rect_stroke(face,2.,(1.5,egui::Color32::LIGHT_BLUE),egui::StrokeKind::Inside);
            if response.clicked(){
                if let Some(point)=response.interact_pointer_pos(){
                    let position=(point-frame.min)/frame.size()*100.;
                    self.seed=Some([position.x,position.y]);
                    self.checked=false;
                }
            }
            if let Some([horizontal,vertical])=self.seed{
                let center=frame.min+frame.size()*egui::vec2(horizontal,vertical)*0.01;
                painter.circle_filled(center,4.,egui::Color32::from_rgb(40,193,125));
                painter.circle_stroke(center,4.,(1.,egui::Color32::WHITE));
            }
        }
    }

    enum Event {
        Faces(Vec<([f32;4],Picture)>),
        Found(Option<Match>),
        Prepared(Prepared),
        Failure(String),
        Finished,
    }

    struct Pending {
        label:&'static str,
        total:usize,
        done:usize,
        cancel:Arc<AtomicBool>,
        rx:mpsc::Receiver<Event>,
    }
    impl Drop for Pending{
        fn drop(&mut self){self.cancel.store(true,Ordering::Relaxed);}
    }

    #[derive(Default)]
    pub(in crate::subscription) struct Poses {
        original:Option<Stamp>,
        faces:Vec<([f32;4],Picture)>,
        selected:Option<usize>,
        matches:Vec<Match>,
        expanded:Option<PhotoId>,
        pending:Option<Pending>,
        completed:Vec<Prepared>,
        errors:Vec<String>,
        skipped:usize,
        note:String,
    }

    fn cropped(base:Arc<ImageF>,crop:Crop)->Arc<ImageF>{
        if crop.is_identity(){base}else{Arc::new(crop.apply(&base))}
    }

    impl Poses {
        pub(in crate::subscription) fn stop(&mut self){
            self.pending=None;
            self.completed.clear();
            self.matches.clear();
            self.note="已停止。已生成的本地任务仍保留在工作目录。".into();
        }

        fn start(&mut self,label:&'static str,total:usize,run:impl FnOnce(&mpsc::Sender<Event>,&AtomicBool)->Result<(),String>+Send+'static){
            self.errors.clear();
            self.note.clear();
            self.completed.clear();
            self.skipped=0;
            let (tx,rx)=mpsc::channel();
            let cancel=Arc::new(AtomicBool::new(false));
            let flag=Arc::clone(&cancel);
            std::thread::spawn(move||{
                if let Err(reason)=run(&tx,&flag){let _=tx.send(Event::Failure(reason));}
                let _=tx.send(Event::Finished);
            });
            self.pending=Some(Pending{label,total,done:0,cancel,rx});
        }

        fn detect(&mut self,app:&App){
            let Some(photo)=app.photo() else{return};
            *self=Self::default();
            self.original=Some(Stamp::new(photo,app.working_px,None));
            let (base,crop)=(Arc::clone(&photo.base),photo.crop);
            self.start("识别当前照片",1,move |tx,_|{
                let model=face::default_model().ok_or("缺少 YuNet 人脸模型")?;
                let source=cropped(base,crop);
                let faces=face::detect_faces(&source,&model)?;
                if faces.is_empty(){return Err("当前照片未识别到人脸，请换一张清晰照片。".into());}
                let rows=faces.into_iter().map(|item|(item.bbox,Picture::face(&source,item.bbox))).collect();
                let _=tx.send(Event::Faces(rows));
                Ok(())
            });
        }

        fn scan(&mut self,app:&App,index:usize){
            let Some(photo)=app.photo() else{return};
            let (base,crop)=(Arc::clone(&photo.base),photo.crop);
            let edit=FaceEdit{bbox:self.faces[index].0,frame:crop,..Default::default()};
            let targets:Vec<_>=app.visible_indices().into_iter().filter(|&target|target!=app.current)
                .map(|target|{
                    let item=&app.photos[target];
                    let name=item.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    (Stamp::new(item,app.working_px,None),name,Arc::clone(&item.base),item.crop)
                }).collect();
            self.matches.clear();
            self.expanded=None;
            self.selected=Some(index);
            if targets.is_empty(){self.note="请再导入一张照片或调整筛选条件。".into();return;}
            self.start("本地匹配其他照片",targets.len(),move|tx,cancel|{
                let search=Search::start(&cropped(base,crop),&edit)?;
                let detector=face::default_model().ok_or("缺少 YuNet 人脸模型")?;
                for (stamp,name,base,crop) in targets{
                    if cancel.load(Ordering::Relaxed){break;}
                    let image=cropped(base,crop);
                    let result=search.find(&image).and_then(|found|{
                        let Some(person)=found else{return Ok(None)};
                        let group=face::detect_faces(&image,&detector)?.len()>1;
                        Ok(Some(Match{stamp,name:name.clone(),person,face:Picture::face(&image,person.bbox),
                            group:group.then(||Picture::new(&image,540)),seed:None,checked:false}))
                    });
                    let event=match result{
                        Ok(hit)=>Event::Found(hit),
                        Err(error)=>Event::Failure(format!("{name} · {error}")),
                    };
                    if tx.send(event).is_err(){break;}
                }
                Ok(())
            });
        }

        fn prepare(&mut self,app:&mut App,style:&Style,prompt:&str,folder:PathBuf){
            if self.pending.is_some() || style.image.kind!=ReferenceKind::Outfit || prompt.trim().is_empty() ||
                !self.original.is_some_and(|stamp|stamp.matches(app)){return;}
            let mut jobs=Vec::new();
            for row in self.matches.iter().filter(|row|row.checked){
                let Some(index)=matching_index(app,row.stamp) else{continue};
                let Some(layer)=clothing(row.group.is_some(),row.seed) else{continue};
                let Some(job)=app.export_job(index,folder.join("merged.png")) else{continue};
                let mut options=job.options;
                let selection=Target::Selection(options.params.local_layers.len());
                options.params.local_layers.push(layer);
                jobs.push((row.stamp,row.name.clone(),job.source_path,options,selection));
            }
            if jobs.is_empty(){self.note="勾选的照片已变化，请重新匹配。".into();return;}
            let reference=Arc::clone(&style.image);
            let prompt=prompt.to_owned();
            self.start("准备三图任务",jobs.len(),move |tx,cancel|{
                for (stamp,name,source,options,selection) in jobs{
                    if cancel.load(Ordering::Relaxed){break;}
                    let result=exchange::prepare_series(&source,&folder,&options,selection,&prompt,&reference,cancel);
                    let event=match result{
                        Ok(task)=>Event::Prepared((task.dir,stamp,name)),
                        Err(error)=>Event::Failure(format!("{name} · {error}")),
                    };
                    if tx.send(event).is_err(){break;}
                }
                Ok(())
            });
        }

        fn poll(&mut self,app:&App,ctx:&egui::Context)->Option<Vec<Prepared>>{
            if self.original.is_some_and(|stamp|!stamp.matches(app)){
                *self=Self::default();
                self.note="当前照片或工作尺寸已变化，请重新识别。".into();
                return None;
            }
            let pending=self.pending.as_mut()?;
            loop {
                match pending.rx.try_recv(){
                    Ok(Event::Faces(faces))=>self.faces=faces,
                    Ok(Event::Found(Some(hit)))=>self.matches.push(hit),
                    Ok(Event::Found(None))=>self.skipped+=1,
                    Ok(Event::Prepared(task))=>self.completed.push(task),
                    Ok(Event::Failure(message))=>self.errors.push(message),
                    Ok(Event::Finished)=>break,
                    Err(mpsc::TryRecvError::Empty)=>{
                        ctx.request_repaint_after(Duration::from_millis(100));
                        return None;
                    }
                    Err(mpsc::TryRecvError::Disconnected)=>{
                        self.errors.push("本地处理意外中断。".into());
                        break;
                    }
                }
                pending.done+=1;
            }
            self.pending=None;
            if self.skipped>0{self.note=format!("未匹配到 {} 张，已跳过。",self.skipped);}
            if self.completed.is_empty(){return None;}
            let mut prepared=std::mem::take(&mut self.completed);
            prepared.retain(|(_,stamp,name)|{
                if matching_index(app,*stamp).is_some(){true}else{
                    self.errors.push(format!("{name} · 准备期间内容已变化，未入队。"));
                    false
                }
            });
            self.matches.retain(|row|!prepared.iter().any(|(_,stamp,_)|*stamp==row.stamp));
            if prepared.is_empty(){return None;}
            self.note=format!("已准备 {} 个本地任务，请在队列里核对附件。",prepared.len());
            Some(prepared)
        }

        pub(in crate::subscription) fn ui(&mut self,ui:&mut egui::Ui,app:&mut App,style:Option<&Style>,prompt:&str)->Option<Vec<Prepared>>{
            let prepared=self.poll(app,ui.ctx());
            egui::CollapsingHeader::new("同人多姿势换装").default_open(true).show(ui,|ui|{
                ui.weak("选当前照片中的人，在其他可见照片中查找。只在本机准备，逐张确认后再发送。");
                if let Some(work)=&self.pending{
                    ui.add(egui::ProgressBar::new(work.done as f32/work.total as f32)
                        .text(format!("{}  {} / {}",work.label,work.done,work.total)));
                    if ui.button("停止准备").clicked(){self.stop();}
                    return;
                }
                if !self.note.is_empty(){ui.label(&self.note);}
                if !self.errors.is_empty(){
                    egui::CollapsingHeader::new(format!("{} 项未完成",self.errors.len())).show(ui,|ui|{
                        for error in &self.errors{ui.colored_label(theme::current(ui.ctx()).status_warn,error);}
                    });
                }
                if ui.button(if self.faces.is_empty(){"识别当前照片"}else{"重新识别"}).clicked(){
                    self.detect(app);
                    return;
                }
                if self.faces.is_empty(){return;}
                let mut chosen=None;
                ui.horizontal_wrapped(|ui|{
                    for (index,(_,face)) in self.faces.iter_mut().enumerate(){
                        ui.push_id(index,|ui|ui.vertical(|ui|{
                            let pick=face.draw(ui,egui::vec2(56.,56.)).clicked();
                            if ui.selectable_label(self.selected==Some(index),format!("匹配 {}",index+1)).clicked() || pick{
                                chosen=Some(index);
                            }
                        }));
                    }
                });
                if let Some(index)=chosen{self.scan(app,index);return;}
                if self.matches.is_empty(){return;}
                ui.label(format!("找到 {} 张候选，请逐张核对。合照需要点选目标衣服。",self.matches.len()));
                egui::ScrollArea::vertical().id_salt("pose-targets").max_height(320.).show(ui,|ui|{
                    for row in &mut self.matches{
                        let stale=matching_index(app,row.stamp).is_none();
                        ui.push_id(row.stamp.photo,|ui|row.row(ui,stale,&mut self.expanded));
                    }
                });
                let Some(style)=style.filter(|style|style.image.kind==ReferenceKind::Outfit) else{
                    ui.weak("请先选择服装参考图。");
                    return;
                };
                let count=self.matches.iter().filter(|row|row.checked).count();
                if ui.add_enabled(count>0 && !prompt.trim().is_empty(),
                    egui::Button::new(format!("准备 {count} 张并加入待预览队列…"))).clicked(){
                    if let Some(folder)=rfd::FileDialog::new().set_title("选择任务保存目录").pick_folder(){
                        self.prepare(app,style,prompt,folder);
                    }
                }
            });
            prepared
        }
    }

    #[cfg(test)]
    mod tests{
        use super::*;
        use crate::gui::tests::app_with_two_photos;

        #[test]
        fn group_images_need_a_new_target_and_single_images_use_neutral_clothing(){
            assert!(clothing(true,None).is_none());
            let selected=clothing(true,Some([32.,58.])).unwrap();
            assert_eq!(selected.shape,Shape::Clothes);
            assert_eq!(selected.include_points,vec![[32.,58.]]);
            let single=clothing(false,None).unwrap();
            assert!(single.include_points.is_empty());
            assert_eq!(single.exposure,0.);
            assert_eq!(single.edge_feather,4.);
        }

        #[test]
        fn target_stamp_follows_reordering_and_rejects_edits_and_resolution_changes(){
            let mut app=app_with_two_photos();
            let stamp=Stamp::new(&app.photos[1],app.working_px,None);
            assert_eq!(matching_index(&app,stamp),Some(1));
            app.photos.swap(0,1);
            assert_eq!(matching_index(&app,stamp),Some(0));
            app.working_px+=1;
            assert!(matching_index(&app,stamp).is_none());
            app.working_px-=1;
            app.photos[0].mark_recipe_dirty();
            assert!(matching_index(&app,stamp).is_none());
        }

        #[test]
        fn cancelled_or_stale_work_never_enters_the_queue(){
            let mut app=app_with_two_photos();
            let mut poses=Poses::default();
            let stamp=Stamp::new(&app.photos[1],app.working_px,None);
            let cancel=Arc::new(AtomicBool::new(false));
            let (tx,rx)=mpsc::channel();
            poses.original=Some(Stamp::new(&app.photos[0],app.working_px,None));
            poses.pending=Some(Pending{label:"test",total:1,done:0,cancel:cancel.clone(),rx});
            tx.send(Event::Prepared(("task".into(),stamp,"photo".into()))).unwrap();
            tx.send(Event::Finished).unwrap();
            app.photos[1].mark_crop_dirty();
            assert!(poses.poll(&app,&egui::Context::default()).is_none());
            assert_eq!(poses.errors.len(),1);
            assert!(cancel.load(Ordering::Relaxed));
            let (_tx,rx)=mpsc::channel();
            cancel.store(false,Ordering::Relaxed);
            poses.pending=Some(Pending{label:"test",total:1,done:0,cancel:cancel.clone(),rx});
            app.photos[0].mark_recipe_dirty();
            assert!(poses.poll(&app,&egui::Context::default()).is_none());
            assert!(cancel.load(Ordering::Relaxed));
            assert!(poses.completed.is_empty());
        }
    }
}
