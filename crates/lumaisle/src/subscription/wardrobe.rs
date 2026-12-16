use super::{exchange::{Reference,ReferenceKind},Style};
use crate::{preview::PreviewFrame,theme};
use eframe::egui;
use lumacore::io::{self,ExportSettings,Format};
use std::{
    fs,
    path::{Path,PathBuf},
    time::{SystemTime,UNIX_EPOCH},
};

const PAGE:usize=3;
const PHOTO:&str="reference.png";
const THUMB:&str="preview.png";
const META:&str="item.json";

#[derive(Default)]
pub(super) struct Wardrobe {
    kind:Option<ReferenceKind>,
    items:Vec<Item>,
    name:String,
    query:String,
    page:usize,
    remove:Option<PathBuf>,
    message:String,
    error:String,
}

struct Item {
    folder:PathBuf,
    name:String,
    prompt:String,
    thumbnail:Option<Result<egui::TextureHandle,String>>,
}

fn category(kind:ReferenceKind)->&'static str {
    match kind {ReferenceKind::Outfit=>"outfit",ReferenceKind::Background=>"background"}
}

fn folder_ok(folder:&Path)->bool{
    let Ok(meta)=fs::symlink_metadata(folder) else{return false};
    #[cfg(windows)]
    if std::os::windows::fs::MetadataExt::file_attributes(&meta)&0x400!=0{return false;}
    meta.is_dir()
}

fn regular(path:&Path,limit:u64)->bool{
    fs::symlink_metadata(path).is_ok_and(|meta|meta.is_file() && (1..=limit).contains(&meta.len()))
}

fn catalog(root:&Path,kind:ReferenceKind)->Result<PathBuf,String>{
    let folder=root.join(category(kind));
    fs::create_dir_all(root).map_err(|err|format!("无法创建本地素材库，{err}"))?;
    if !folder_ok(root){return Err("素材库目录无效".into());}
    fs::create_dir_all(&folder).map_err(|err|format!("无法打开素材库，{err}"))?;
    if !folder_ok(&folder){return Err("素材分类目录无效".into());}
    Ok(folder)
}

fn read_item(folder:&Path,kind:ReferenceKind)->Option<Item>{
    let id=folder.file_name()?.to_str()?;
    if id.len()!=32 || !id.bytes().all(|ch|ch.is_ascii_hexdigit()) || !folder_ok(folder){return None;}
    let meta=folder.join(META);
    if !regular(&meta,32768) || !regular(&folder.join(PHOTO),16*1024*1024){return None;}
    let record:serde_json::Value=serde_json::from_slice(&fs::read(meta).ok()?).ok()?;
    if record["version"]!=1 || record["kind"]!=category(kind){return None;}
    let name=record["name"].as_str()?.trim();
    let prompt=record["prompt"].as_str()?;
    if name.is_empty() || name.len()>256 || prompt.len()>4096 || prompt.contains('\0'){return None;}
    Some(Item{folder:folder.to_owned(),name:name.into(),prompt:prompt.into(),thumbnail:None})
}

fn list(root:&Path,kind:ReferenceKind)->Result<Vec<Item>,String>{
    let folder=catalog(root,kind)?;
    let entries=fs::read_dir(folder).map_err(|err|format!("无法读取素材库，{err}"))?;
    let mut items=Vec::new();
    for entry in entries {
        let path=entry.map_err(|err|format!("无法读取素材条目，{err}"))?.path();
        if let Some(item)=read_item(&path,kind){items.push(item);}
    }
    items.sort_by(|left,right|right.folder.cmp(&left.folder));
    Ok(items)
}

fn save(root:&Path,image:&Reference,name:&str,prompt:&str)->Result<String,String>{
    let name=name.trim();
    if name.is_empty() || name.chars().count()>40 || name.chars().any(char::is_control){
        return Err("请输入 1 到 40 个字符的素材名称".into());
    }
    if prompt.len()>4096 || prompt.contains('\0'){return Err("编辑要求过长或含无效字符".into());}
    let existing=list(root,image.kind)?;
    let mut unique=name.to_owned();
    let mut suffix=2;
    while existing.iter().any(|item|item.name.eq_ignore_ascii_case(&unique)){
        unique=format!("{name} ({suffix})");
        suffix+=1;
    }
    let thumb=io::decode(image.bytes())?.img.fit_within(144);
    let encoded=io::encode(&thumb,&ExportSettings{format:Format::Png,keep_exif:false,..Default::default()},None)?;
    let record=serde_json::json!({"version":1,"kind":category(image.kind),"name":unique,"prompt":prompt});
    let folder=catalog(root,image.kind)?;
    let id=SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let item=loop {
        let entry=folder.join(format!("{:032x}",id+u128::from(suffix as u32)));
        match fs::create_dir(&entry){
            Ok(())=>break entry,
            Err(err) if err.kind()==std::io::ErrorKind::AlreadyExists=>suffix+=1,
            Err(err)=>return Err(format!("无法创建素材条目，{err}")),
        }
    };
    let result=(||{
        fs::write(item.join(PHOTO),image.bytes())?;
        fs::write(item.join(THUMB),encoded)?;
        fs::write(item.join(META),record.to_string())
    })();
    if let Err(err)=result {
        for part in [META,THUMB,PHOTO]{let _=fs::remove_file(item.join(part));}
        let _=fs::remove_dir(item);
        return Err(format!("保存本地素材失败，{err}"));
    }
    Ok(unique)
}

fn remove_item(root:&Path,kind:ReferenceKind,folder:&Path)->Result<(),String>{
    let parent=catalog(root,kind)?;
    if folder.parent()!=Some(parent.as_path()) || read_item(folder,kind).is_none(){
        return Err("素材已移动或不存在，请刷新".into());
    }
    let entries=fs::read_dir(folder).map_err(|err|err.to_string())?;
    for entry in entries {
        let path=entry.map_err(|err|err.to_string())?.path();
        if !matches!(path.file_name().and_then(|name|name.to_str()),Some(PHOTO|THUMB|META)) ||
            !regular(&path,16*1024*1024){
            return Err("此条目含其他文件，已取消移除".into());
        }
    }
    for part in [THUMB,PHOTO,META]{
        if let Err(err)=fs::remove_file(folder.join(part)){
            if err.kind()!=std::io::ErrorKind::NotFound{return Err(format!("移除素材失败，{err}"));}
        }
    }
    fs::remove_dir(folder).map_err(|err|format!("移除素材目录失败，{err}"))
}

fn thumbnail(ctx:&egui::Context,folder:&Path)->Result<egui::TextureHandle,String>{
    let path=folder.join(THUMB);
    if !regular(&path,256*1024){return Err("缩略图不可用".into());}
    let image=io::decode(&fs::read(path).map_err(|err|err.to_string())?)?.img;
    if image.w.max(image.h)>144{return Err("缩略图尺寸异常".into());}
    Ok(ctx.load_texture("wardrobe",PreviewFrame::from_image_f(&image).into_color_image(),egui::TextureOptions::LINEAR))
}

impl Wardrobe {
    fn reload(&mut self,root:&Path,kind:ReferenceKind){
        self.kind=Some(kind);
        self.remove=None;
        self.error.clear();
        self.items.clear();
        match list(root,kind){
            Ok(items)=>self.items=items,
            Err(err)=>self.error=err,
        }
    }

    pub(super) fn ui(&mut self,ui:&mut egui::Ui,kind:ReferenceKind,current:Option<&Style>,prompt:&str)->Option<(PathBuf,String)>{
        let mut selection=None;
        let label=if kind==ReferenceKind::Outfit{"服装素材库"}else{"布景素材库"};
        egui::CollapsingHeader::new(label).default_open(true).show(ui,|ui|{
            let Some(dirs)=directories::BaseDirs::new() else{ui.weak("无法定位本机数据目录");return};
            let root=dirs.data_local_dir().join("LumaIsle").join("wardrobe-v1");
            if self.kind!=Some(kind){
                *self=Self::default();
                self.reload(&root,kind);
            }
            if let Some(style)=current.filter(|style|style.image.kind==kind) {
                ui.horizontal_wrapped(|ui|{
                    ui.add(egui::TextEdit::singleline(&mut self.name).desired_width((ui.available_width()-112.).max(80.))
                        .hint_text("为当前参考图命名").char_limit(40));
                    if ui.button("收藏当前参考").on_hover_text("仅保存本机参考图副本和当前编辑要求").clicked(){
                        match save(&root,&style.image,&self.name,prompt){
                            Ok(name)=>{
                                self.name.clear();
                                self.query.clear();
                                self.page=0;
                                self.message=format!("已收藏「{name}」");
                                self.reload(&root,kind);
                            }
                            Err(err)=>self.error=err,
                        }
                    }
                });
            }
            ui.horizontal_wrapped(|ui|{
                if ui.add(egui::TextEdit::singleline(&mut self.query).desired_width((ui.available_width()-70.).max(100.))
                    .hint_text("搜索名称或编辑要求").char_limit(80)).changed(){
                    self.page=0;
                    self.remove=None;
                }
                if ui.small_button("刷新").clicked(){self.message.clear();self.reload(&root,kind);}
            });
            let filter=self.query.trim().to_lowercase();
            let hits:Vec<_>=self.items.iter().enumerate().filter(|(_,item)|filter.is_empty() ||
                item.name.to_lowercase().contains(&filter) || item.prompt.to_lowercase().contains(&filter))
                .map(|(index,_)|index).collect();
            let pages=hits.len().div_ceil(PAGE).max(1);
            self.page=self.page.min(pages-1);
            let visible=&hits[self.page*PAGE..((self.page+1)*PAGE).min(hits.len())];
            let mut confirmed=None;
            for (index,item) in self.items.iter_mut().enumerate(){
                if !visible.contains(&index){item.thumbnail=None;continue;}
                ui.push_id(&item.folder,|ui|{
                    ui.horizontal(|ui|{
                        let preview=item.thumbnail.get_or_insert_with(||thumbnail(ui.ctx(),&item.folder));
                        let (rect,_)=ui.allocate_exact_size(egui::vec2(64.,48.),egui::Sense::hover());
                        if let Ok(tex)=preview{
                            let size=tex.size_vec2();
                            let scale=(rect.width()/size.x).min(rect.height()/size.y);
                            ui.painter().image(tex.id(),egui::Rect::from_center_size(rect.center(),size*scale),
                                egui::Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.,1.)),egui::Color32::WHITE);
                        }else{
                            ui.painter().text(rect.center(),egui::Align2::CENTER_CENTER,"无预览",egui::FontId::proportional(11.),ui.visuals().weak_text_color());
                        }
                        ui.vertical(|ui|{
                            ui.add(egui::Label::new(&item.name).truncate()).on_hover_text(&item.name);
                            ui.horizontal_wrapped(|ui|{
                                if self.remove.as_ref()==Some(&item.folder){
                                    if ui.small_button("确认移除副本").clicked(){confirmed=Some(item.folder.clone());}
                                    if ui.small_button("取消").clicked(){self.remove=None;}
                                }else{
                                    if ui.small_button("使用参考和要求").on_hover_text(&item.prompt).clicked(){
                                        if read_item(&item.folder,kind).is_some(){
                                            selection=Some((item.folder.join(PHOTO),item.prompt.clone()));
                                            self.message.clear();
                                            self.error.clear();
                                        }else{self.error="素材已移动或不存在，请刷新".into();}
                                    }
                                    if ui.small_button("移除").on_hover_text("仅移除素材库副本，不影响原图或已准备的任务").clicked(){self.remove=Some(item.folder.clone());}
                                }
                            });
                        });
                    });
                });
            }
            if let Some(folder)=confirmed{
                match remove_item(&root,kind,&folder){
                    Ok(())=>{self.message="已移除本地素材副本".into();self.reload(&root,kind);}
                    Err(err)=>{self.error=err;self.remove=None;}
                }
            }
            if hits.is_empty(){
                ui.weak(if self.items.is_empty(){"选择参考图后即可收藏，保存在本机。"}else{"没有匹配项"});
            }else if pages>1 {
                ui.horizontal_wrapped(|ui|{
                    if ui.add_enabled(self.page>0,egui::Button::new("上一页")).clicked(){self.page-=1;self.remove=None;}
                    ui.small(format!("{} / {pages} · {} 件",self.page+1,hits.len()));
                    if ui.add_enabled(self.page+1<pages,egui::Button::new("下一页")).clicked(){self.page+=1;self.remove=None;}
                });
            }
            if !self.error.is_empty(){ui.colored_label(theme::current(ui.ctx()).status_err,&self.error);}
            else if !self.message.is_empty(){ui.small(&self.message);}
        });
        selection
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use lumacore::image::ImageF;

    #[test]
    fn persistent_copies_do_not_depend_on_the_original_or_accept_foreign_paths(){
        let id=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let temp=std::env::temp_dir().join(format!("lumaisle-wardrobe-{}-{id}",std::process::id()));
        fs::create_dir(&temp).unwrap();
        let root=temp.join("wardrobe");
        let original=temp.join("reference.png");
        let bytes=io::encode(&ImageF::new(200,100),&ExportSettings{format:Format::Png,..Default::default()},None).unwrap();
        fs::write(&original,&bytes).unwrap();
        let source=Reference::open(&original,ReferenceKind::Outfit).unwrap();
        assert!(save(&root,&source,"  ","").is_err());
        assert_eq!(save(&root,&source," 海军蓝 ","西装白衬衫").unwrap(),"海军蓝");
        assert_eq!(save(&root,&source,"海军蓝","无领带").unwrap(),"海军蓝 (2)");
        assert!(list(&root,ReferenceKind::Background).unwrap().is_empty());
        let items=list(&root,ReferenceKind::Outfit).unwrap();
        assert_eq!(items.len(),2);
        let saved=items.iter().find(|item|item.name=="海军蓝").unwrap();
        assert_eq!(saved.prompt,"西装白衬衫");
        assert_eq!(fs::read(saved.folder.join(PHOTO)).unwrap(),source.bytes());
        assert!(!fs::read_to_string(saved.folder.join(META)).unwrap().contains("reference.png"));
        assert!(items.iter().all(|item|item.thumbnail.is_none()));
        assert!(remove_item(&root,ReferenceKind::Outfit,&temp).is_err());
        assert!(remove_item(&root,ReferenceKind::Background,&saved.folder).is_err());
        let extra=saved.folder.join("user-file");
        fs::write(&extra,b"keep").unwrap();
        assert!(remove_item(&root,ReferenceKind::Outfit,&saved.folder).is_err());
        assert_eq!(fs::read(&extra).unwrap(),b"keep");
        fs::remove_file(extra).unwrap();
        for item in items{remove_item(&root,ReferenceKind::Outfit,&item.folder).unwrap();}
        assert_eq!(fs::read(&original).unwrap(),bytes);
        assert!(list(&root,ReferenceKind::Outfit).unwrap().is_empty());
        fs::remove_file(original).unwrap();
        for kind in [ReferenceKind::Outfit,ReferenceKind::Background]{fs::remove_dir(catalog(&root,kind).unwrap()).unwrap();}
        fs::remove_dir(root).unwrap();
        fs::remove_dir(temp).unwrap();
    }
}
