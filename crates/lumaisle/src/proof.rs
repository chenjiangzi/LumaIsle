//! Offline proofing. No source image, EXIF, filesystem paths or network links
//! leave the application. A returned list must match the entire visible album.
use std::{
    collections::{BTreeMap, BTreeSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
};
use eframe::egui;
use crate::gui::App;
use crate::preview::{PhotoId, PreviewFrame};

struct Proof<'a> {
    id: PhotoId,
    key: String,
    name: String,
    frame: &'a PreviewFrame,
}

impl<'a> Proof<'a> {
    fn new(id: PhotoId, path: &Path, size: (usize, usize), frame: &'a PreviewFrame) -> Result<Self, String> {
        let name = path.file_name().ok_or("无法确定选片文件名")?.to_string_lossy().into_owned();
        if frame.width == 0 || frame.height == 0 || frame.width.checked_mul(frame.height) != Some(frame.pixels.len()) {
            return Err(format!("{name} 的缩略图不可用"));
        }
        // Stable across reopening the same files with new PhotoIds in this build.
        // A moved source or a changed thumbnail requires a fresh proof.
        let mut hash = DefaultHasher::new();
        std::path::absolute(path).unwrap_or_else(|_| path.to_owned()).hash(&mut hash);
        size.hash(&mut hash);
        frame.pixels.hash(&mut hash);
        Ok(Self { id, key: format!("{:016x}", hash.finish()), name, frame })
    }
}

fn html(album: &[Proof<'_>]) -> Result<String, String> {
    let (head, tail) = include_str!("proof.html").split_once("<!--photos-->").unwrap();
    let mut page = head.to_owned();
    for (i, photo) in album.iter().enumerate() {
        let frame = photo.frame;
        let mut image = lumacore::image::ImageF::new(frame.width, frame.height);
        for (index, px) in frame.pixels.iter().enumerate() {
            image.set(index, [px.r(), px.g(), px.b()].map(|c| c as f32 / 255.0));
        }
        let url = lumacore::ai::data_url(&image)?;
        let name = photo.name.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let key = &photo.key;
        page.push_str(&format!(
            r#"<label><img loading="lazy" src="{url}" alt="照片 {0}"><span><input type="checkbox" value="{key}">{0} · {name}</span><textarea rows="2" maxlength="500" placeholder="给摄影师的意见" aria-label="照片 {0} 的修改意见"></textarea></label>"#,
            i + 1
        ));
    }
    page.push_str(tail);
    Ok(page)
}

fn read_picks(album: &[Proof<'_>], bytes: &[u8]) -> Result<(BTreeSet<PhotoId>,BTreeMap<PhotoId,String>), String> {
    const MISMATCH: &str = "选片册不匹配，请恢复导出时的可见照片和筛选条件";
    let doc: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| "选片清单格式错误")?;
    if doc["format"] != "lumaisle-picks-1" {
        return Err("请选择由光屿选片册下载的 JSON 清单".into());
    }
    let ids: BTreeMap<&str, PhotoId> = album.iter().map(|p| (p.key.as_str(), p.id)).collect();
    let keys = doc["album"].as_array().ok_or(MISMATCH)?;
    if keys.len() != album.len() || ids.len() != album.len()
        || keys.iter().filter_map(|v| v.as_str()).collect::<BTreeSet<_>>() != ids.keys().copied().collect()
    {
        return Err(MISMATCH.into());
    }
    let mut result = BTreeSet::new();
    for key in doc["selected"].as_array().ok_or("缺少已选照片列表")? {
        let id = ids.get(key.as_str().ok_or(MISMATCH)?).ok_or(MISMATCH)?;
        if !result.insert(*id) {
            return Err("清单包含重复选项，未更改当前选择".into());
        }
    }
    if result.is_empty() {
        return Err("清单未包含已选照片，未更改当前选择".into());
    }
    let mut comments=BTreeMap::new();
    if let Some(values)=doc.get("comments"){
        for(key,text)in values.as_object().ok_or("选片意见格式错误")?{
            let id=ids.get(key.as_str()).filter(|id|result.contains(id)).ok_or(MISMATCH)?;
            let text=text.as_str().ok_or("客户意见须为文字")?.trim();
            if text.chars().count()>500||text.contains('\0'){return Err("客户意见过长或含无效字符".into());}
            if !text.is_empty(){comments.insert(*id,text.to_owned());}
        }
    }
    Ok((result,comments))
}

impl App {
    fn proofs(&self) -> Result<Vec<Proof<'_>>, String> {
        let mut album = Vec::new();
        let mut seen = BTreeSet::new();
        for index in self.visible_indices() {
            let p = &self.photos[index];
            let mut entry = Proof::new(p.id, &p.path, p.source_dims, p.thumbnail.as_ref().ok_or("部分照片缺少缩略图")?)?;
            if p.variant>0{
                entry.key.push_str(&format!("-v{}",p.variant));
                entry.name.push_str(&format!(" · 副本 {}",p.variant));
            }
            if !seen.insert(entry.key.clone()) {
                return Err("存在相同来源的重复照片，请先移除重复项".into());
            }
            album.push(entry);
        }
        if album.is_empty() {
            return Err("当前没有可见照片".into());
        }
        Ok(album)
    }

    fn write_proof(&self, path: &Path) -> Result<String, String> {
        let album = self.proofs()?;
        let target = lumacore::batch::write_new_output(path, html(&album)?.as_bytes())?;
        Ok(format!("已导出 {} 张原图缩略图至 {}", album.len(), target.display()))
    }

    fn restore_picks(&mut self, path: &Path) -> Result<String, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("无法读取选片清单：{e}"))?;
        let (picks,comments) = read_picks(&self.proofs()?, &bytes)?;
        let count=comments.len();
        for photo in &mut self.photos{
            if let Some(note)=comments.get(&photo.id).filter(|n|n.as_str()!=photo.metadata.customer_note){
                photo.history.push(photo.snapshot("客户意见"));
                photo.metadata.customer_note=note.clone();
            }
        }
        if count>0{self.mark_autosave_dirty();}
        self.selected = picks;
        self.batch_export.scope = crate::export::Scope::Selected;
        Ok(format!("已选中 {} 张并切换至“已选”导出，收到 {count} 条客户意见，原有评分未变", self.selected.len()))
    }

    pub(crate) fn proof_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let ready = !self.photos.is_empty() && self.loading.1 == 0;
            if ui.add_enabled(ready, egui::Button::new("导出选片册…"))
                .on_hover_text("按选片栏顺序导出可见照片的原图缩略图与文件名，生成离线 HTML")
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new().set_file_name("光屿选片册.html")
                    .add_filter("本地选片册", &["html"]).save_file()
                {
                    self.note(self.write_proof(&path).unwrap_or_else(|e| e));
                }
            }
            if ui.add_enabled(ready, egui::Button::new("读回选片…"))
                .on_hover_text("导入客户下载的 JSON，匹配当前可见照片后替换全部已选项（含隐藏项），保留评分")
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new().add_filter("选片清单", &["json"]).pick_file() {
                    let note = self.restore_picks(&path).unwrap_or_else(|e| e);
                    self.note(note);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn offline_proof_escapes_filenames_and_matches_photos_even_after_sorting() {
        let frame = PreviewFrame { width: 4, height: 3, pixels: vec![egui::Color32::RED; 12] };
        let make = |id, name: &str| Proof::new(PhotoId(id), Path::new(name), (4, 3), &frame).unwrap();
        let album = [make(8, "private/a<&>.png"), make(2, "another/a<&>.png")];
        let page = html(&album).unwrap();
        assert!(page.contains("a&lt;&amp;&gt;.png"));
        assert!(!page.contains("private"));
        assert!(!page.contains("another"));
        assert_eq!(page.matches("data:image/jpeg;base64,").count(), 2);
        let keys = [&album[0].key, &album[1].key];
        let doc = |selected: Vec<&str>| json!({
            "format":"lumaisle-picks-1", "album":keys, "selected":selected
        }).to_string().into_bytes();
        let valid = doc(vec![keys[1]]);
        let reopened = [make(42, "another/a<&>.png"), make(43, "private/a<&>.png")];
        assert_eq!(read_picks(&reopened, &valid).unwrap().0, BTreeSet::from([PhotoId(42)]));
        let note=|k:&str,value:&str|json!({"format":"lumaisle-picks-1","album":keys,"selected":[keys[1]],"comments":{(k):value}}).to_string().into_bytes();
        assert_eq!(read_picks(&reopened,&note(keys[1],"保留原光线")).unwrap().1[&PhotoId(42)],"保留原光线");
        assert!(read_picks(&reopened,&note(keys[0],"未勾选")).is_err());
        assert!(read_picks(&reopened,&note(keys[1],&"a".repeat(501))).is_err());
        assert!(read_picks(&reopened[..1], &valid).is_err());
        assert!(read_picks(&album, &doc(vec![keys[0], keys[0]])).is_err());
        assert!(read_picks(&album, &doc(vec!["unknown"])).is_err());
        assert!(read_picks(&album, &doc(vec![])).is_err());
    }
}
