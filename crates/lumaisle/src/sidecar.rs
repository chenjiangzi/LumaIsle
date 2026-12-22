use crate::{
    gui::{App, ColorTag, Photo},
    preview::PhotoId,
};
use eframe::egui;
use lumacore::{
    project::Project,
    xmp::{self, Edit, Metadata},
};
use std::path::Path;

impl Photo {
    pub(crate) fn sidecar_project(&self) -> Project {
        Project {
            params: self.params.clone(),
            crop: self.crop,
            raw: self.raw.clone(),
            rating: self.rating,
            color_tag: self.color_tag.map(|t| t.key().to_owned()),
            variant: self.variant,
            metadata: self.metadata.clone(),
            ..Project::new(&self.path)
        }
    }
    pub(crate) fn merge_xmp(&mut self, edit: &Edit, metadata: bool) -> Result<(), String> {
        let mut incoming = self.sidecar_project();
        edit.apply(&mut incoming, metadata)?;
        let mut before = self.snapshot(if metadata {
            "载入 XMP"
        } else {
            "套用 XMP 预设"
        });
        if metadata {
            before.curation = Some((self.rating, self.color_tag));
        }
        self.history.push(before);
        let recrop = self.crop != incoming.crop;
        self.params = incoming.params;
        self.raw = incoming.raw;
        self.crop = incoming.crop;
        self.metadata = incoming.metadata;
        self.rating = incoming.rating;
        self.color_tag = incoming.color_tag.as_deref().and_then(ColorTag::from_key);
        if recrop {
            self.mark_crop_dirty();
        } else {
            self.mark_recipe_dirty();
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Panel {
    draft: Option<(PhotoId, Metadata)>,
    keywords: String,
    hierarchical: String,
    shift: i32,
    saved: Option<(String, String)>,
    pub message: String,
}
impl App {
    pub(crate) fn read_sidecar(&mut self, path: &Path) {
        if self.photo().is_none() {
            self.note("请先选择要应用旁车的照片".into());
            return;
        }
        let result = xmp::read(path).and_then(|edit| {
            self.photo_mut().unwrap().merge_xmp(&edit, true)?;
            Ok(edit.ignored.len())
        });
        match result {
            Ok(n) => {
                self.sidecar.draft = None;
                self.reconcile_current_with_filter();
                self.mark_autosave_dirty();
                self.sidecar.message =
                    format!("已载入 XMP，跳过 {n} 个未映射字段。原旁车保持不变。");
            }
            Err(e) => self.sidecar.message = format!("未载入，{e}"),
        }
        self.note(self.sidecar.message.clone());
    }
    pub(crate) fn xmp_export_dialog(&mut self, preset: bool) {
        let Some(photo) = self.photo() else {
            return;
        };
        let source = photo.sidecar_project();
        let default = xmp::for_copy(&photo.path, photo.variant);
        let Some(path) = rfd::FileDialog::new()
            .set_directory(photo.path.parent().unwrap_or(Path::new(".")))
            .add_filter("XMP 旁车", &["xmp"])
            .set_file_name(if preset {
                "光屿调色.xmp".into()
            } else {
                default
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
            .save_file()
        else {
            return;
        };
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        self.sidecar.message = match xmp::write(&path, &source, preset.then_some(name.as_ref())) {
            Ok(saved) => format!("已另存 {}", saved.display()),
            Err(e) => format!("XMP 保存失败，{e}"),
        };
        self.note(self.sidecar.message.clone());
    }
    pub(crate) fn xmp_import_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("XMP 旁车 / Camera Raw XML", &["xmp", "acr"])
            .pick_file()
        {
            self.read_sidecar(&path);
        }
    }
    pub(crate) fn xmp_import_presets(&mut self) {
        let Some(files) = rfd::FileDialog::new()
            .add_filter("Lightroom 预设", &["xmp"])
            .pick_files()
        else {
            return;
        };
        let mut store = self.user_presets.clone();
        let mut skipped = 0;
        let mut last_error = String::new();
        for file in files {
            let result = xmp::read(&file).and_then(|edit| {
                if !edit.has_edit() {
                    return Err("该文件不含可映射调色参数".into());
                }
                let mut p = Project::default();
                edit.apply(&mut p, false)?;
                let name = file.file_stem().unwrap_or_default().to_string_lossy();
                let label = edit.title().unwrap_or(&name).to_owned();
                store.add(label, p.params);
                store.presets.last_mut().unwrap().sidecar = Some(edit.tone_only());
                Ok(())
            });
            if let Err(e) = result {
                skipped += 1;
                last_error = e;
            }
        }
        let count = store.presets.len() - self.user_presets.presets.len();
        if count > 0 {
            if let Some(path) = self.user_presets_path.as_ref() {
                if let Err(e) = store.save(path) {
                    self.note(e);
                    return;
                }
            }
            self.user_presets = store;
            self.preset_thumbs_for = None;
            self.preset_drawer_tab = 1;
        }
        self.sidecar.message =
            format!("已导入 {count} 套 XMP 预设，跳过 {skipped} 份。{last_error}");
        self.note(self.sidecar.message.clone());
    }

    pub(crate) fn sidecar_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("导入 XMP 预设…").clicked() {
                self.xmp_import_presets();
            }
            if ui
                .add_enabled(self.photo().is_some(), egui::Button::new("另存预设…"))
                .clicked()
            {
                self.xmp_export_dialog(true);
            }
        });
        let Some(photo) = self.photo() else {
            ui.weak("打开照片后可读写单图旁车、星级、关键词和版权信息。");
            return;
        };
        let id = photo.id;
        let current = photo.metadata.clone();
        let date = photo.capture.date.clone().unwrap_or_default();
        let description = photo.shooting().description();
        let default = xmp::for_copy(&photo.path, photo.variant);
        let companion = default.with_extension("acr");
        if self.sidecar.draft.as_ref().is_none_or(|(k, _)| *k != id) {
            self.sidecar.draft = Some((id, current.clone()));
            self.sidecar.keywords = current.keywords.join("，");
            self.sidecar.hierarchical = current.hierarchical.join("，");
        }
        ui.separator();
        ui.label(egui::RichText::new("作品信息").strong());
        if !description.is_empty() {
            ui.small(&description);
        }
        if !current.customer_note.is_empty() {
            ui.label(format!("客户意见   {}", current.customer_note));
        }
        let (_, draft) = self.sidecar.draft.as_mut().unwrap();
        egui::Grid::new("iptc-info")
            .num_columns(2)
            .spacing([12., 7.])
            .show(ui, |ui| {
                for (label, text) in [
                    ("作品名", &mut draft.title),
                    ("摄影师", &mut draft.creator),
                    ("项目编号", &mut draft.job),
                    ("客户 · 仅工程", &mut draft.client),
                    ("版权声明", &mut draft.copyright),
                    ("拍摄城市", &mut draft.city),
                    ("国家或地区", &mut draft.country),
                    ("关键词", &mut self.sidecar.keywords),
                    ("层级关键词", &mut self.sidecar.hierarchical),
                ] {
                    ui.label(label);
                    ui.add(
                        egui::TextEdit::singleline(text)
                            .desired_width(350.)
                            .char_limit(1536),
                    );
                    ui.end_row();
                }
                ui.label("作品说明");
                ui.add(
                    egui::TextEdit::multiline(&mut draft.description)
                        .desired_width(350.)
                        .desired_rows(2)
                        .char_limit(4096),
                );
                ui.end_row();
            });
        ui.weak("关键词用逗号分隔，层级示例为 旅行|广州。");
        ui.horizontal_wrapped(|ui| {
            if ui
                .small_button("暂存署名模板")
                .on_hover_text("保留本次会话的摄影师与版权声明")
                .clicked()
            {
                self.sidecar.saved = Some((draft.creator.clone(), draft.copyright.clone()));
            }
            if let Some((author, rights)) = &self.sidecar.saved {
                if ui.small_button("填入署名模板").clicked() {
                    draft.creator = author.clone();
                    draft.copyright = rights.clone();
                }
            }
        });
        ui.collapsing("拍摄时间与位置", |ui|{
            if !date.is_empty(){ui.small(format!("原始拍摄时间  {date}"));}
            ui.horizontal_wrapped(|ui|{
                ui.label("拍摄时间");
                ui.add(egui::TextEdit::singleline(&mut draft.captured).hint_text("2024-10-19T08:30:00").desired_width(248.));
                if !date.is_empty()&&ui.small_button("填入原始值").clicked(){
                    draft.captured=xmp::shift_time(&date,0).unwrap_or_default();
                }
            });
            let mut enabled=draft.coordinates.is_some();
            if ui.checkbox(&mut enabled,"保存经纬度到工程与 XMP").changed(){
                draft.coordinates=enabled.then_some([0.,0.]);
            }
            if let Some([lat,lon])=&mut draft.coordinates{
                ui.horizontal_wrapped(|ui|{
                    ui.label("纬度");ui.add(egui::DragValue::new(lat).range(-90.0..=90.).fixed_decimals(6).speed(0.00005));
                    ui.label("经度");ui.add(egui::DragValue::new(lon).range(-180.0..=180.).fixed_decimals(6).speed(0.00005));
                });
            }
            ui.small("南纬与西经为负值。旁车和工程会包含这里填写的位置。取消只影响此记录，原片中的 EXIF 另由导出选项控制。");
        });
        let tags = |s: &str| {
            s.split([',', '，'])
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect()
        };
        draft.keywords = tags(&self.sidecar.keywords);
        draft.hierarchical = tags(&self.sidecar.hierarchical);
        if !current.collection.is_empty() {
            ui.label(format!("原收藏集   {}", current.collection.join(" · ")));
        }
        let mut next = draft.clone();
        let valid_time = next.captured.is_empty()
            || next.captured == current.captured
            || xmp::shift_time(&next.captured, 0).is_ok();
        if !valid_time {
            ui.colored_label(crate::theme::STATUS_ERR, "请填写有效时间或清空输入框");
        }
        if next.captured != current.captured && valid_time && !next.captured.is_empty() {
            next.captured = xmp::shift_time(&next.captured, 0).unwrap();
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(valid_time && next != current, egui::Button::new("应用信息"))
                .clicked()
            {
                self.edit_current("编辑作品信息", false, |p| p.metadata = next.clone());
                self.sidecar.draft = None;
                self.reconcile_current_with_filter();
                self.sidecar.message = "已保存到当前照片的编辑记录".into();
            }
            if ui.button("重新读取").clicked() {
                self.sidecar.draft = None;
            }
            let n = self.selected.len();
            if ui
                .add_enabled(
                    n > 0,
                    egui::Button::new(format!("同步署名与版权到已选 {n} 张")),
                )
                .clicked()
            {
                for p in self
                    .photos
                    .iter_mut()
                    .filter(|p| self.selected.contains(&p.id))
                {
                    p.history.push(p.snapshot("批量署名"));
                    p.metadata.creator.clone_from(&next.creator);
                    p.metadata.copyright.clone_from(&next.copyright);
                }
                self.mark_autosave_dirty();
                self.sidecar.message = format!("已同步 {n} 张的署名与版权，未修改照片原文件");
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("已选照片时钟偏差");
            ui.add(
                egui::DragValue::new(&mut self.sidecar.shift)
                    .range(-31536000..=31536000)
                    .suffix(" 秒"),
            );
            if ui
                .add_enabled(
                    next == current && self.sidecar.shift != 0 && !self.selected.is_empty(),
                    egui::Button::new("批量校时"),
                )
                .on_hover_text(
                    "在各自拍摄时间上加减秒数。缺少有效时间时跳过，记录可撤销，原片保持不变。",
                )
                .clicked()
            {
                let mut count = 0;
                for p in self
                    .photos
                    .iter_mut()
                    .filter(|p| self.selected.contains(&p.id))
                {
                    let t = if p.metadata.captured.is_empty() {
                        p.capture.date.as_deref().unwrap_or_default()
                    } else {
                        &p.metadata.captured
                    };
                    if let Ok(time) = xmp::shift_time(t, self.sidecar.shift.into()) {
                        p.history.push(p.snapshot("批量校时"));
                        p.metadata.captured = time;
                        count += 1;
                    }
                }
                self.sidecar.message =
                    format!("已调整 {count} 张，跳过 {} 张", self.selected.len() - count);
                if count > 0 {
                    self.mark_autosave_dirty();
                    self.sidecar.draft = None;
                    self.reconcile_current_with_filter();
                }
            }
        });
        if self.photo().is_none_or(|p| p.id != id) {
            return;
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui.button("载入 XMP…").clicked() {
                self.xmp_import_dialog();
            }
            if ui
                .add_enabled(default.is_file(), egui::Button::new("读取同名旁车"))
                .clicked()
            {
                self.read_sidecar(&default);
            }
            if ui
                .add_enabled(next == current, egui::Button::new("另存 XMP…"))
                .on_disabled_hover_text("请先应用作品信息")
                .clicked()
            {
                self.xmp_export_dialog(false);
            }
            if ui
                .add_enabled(
                    !self.selected.is_empty() && next == current,
                    egui::Button::new("导出已选旁车"),
                )
                .clicked()
            {
                let mut done = 0;
                let mut errors = Vec::new();
                for p in self.photos.iter().filter(|p| self.selected.contains(&p.id)) {
                    match xmp::write(
                        &xmp::for_copy(&p.path, p.variant),
                        &p.sidecar_project(),
                        None,
                    ) {
                        Ok(_) => done += 1,
                        Err(e) => errors.push(e),
                    }
                }
                self.sidecar.message = format!(
                    "已另存 {done} 份旁车，失败 {} 份。{}",
                    errors.len(),
                    errors.first().map_or("", String::as_str)
                );
            }
        });
        ui.weak(
            "只合并可映射的字段。保存时如遇同名文件自动编号。复杂蒙版、修复和图层请另存光屿工程。",
        );
        if companion.is_file() {
            ui.weak("检测到同名 ACR。保留原文件，不解码 Adobe 专有蒙版。");
        }
        ui.label(&self.sidecar.message);
    }
}
