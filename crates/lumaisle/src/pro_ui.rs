//! Per-photo colour development. Only an explicit Apply changes the edit.
//! Fitting two full-size charts is off the UI thread, and a late result
//! cannot retarget a different picture or a more recent development.
use crate::{gui::App, preview::PhotoId, widgets};
use eframe::egui;
use lumacore::{
    io::{ColorSpace, Format},
    professional::{fit_images, CameraProfile, Chart},
    raw::Settings,
};
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

struct Fit {
    photo: PhotoId,
    original: Settings,
    pending: Settings,
    result: Receiver<Result<CameraProfile, String>>,
}

pub(crate) struct Panel {
    pub expand: bool,
    draft: Option<(PhotoId, Settings, Settings)>,
    job: Option<Fit>,
    name: String,
    columns: usize,
    rows: usize,
    warm_kelvin:u16,
    cool_kelvin:u16,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            expand: false,
            draft: None,
            job: None,
            name: "相机标定".into(),
            columns: 6,
            rows: 4,
            warm_kelvin:3200,
            cool_kelvin:6500,
        }
    }
}

fn install(
    draft: &mut Settings,
    profile: CameraProfile,
    camera: Option<&str>,
) -> Result<(), String> {
    profile.validate()?;
    profile.check_camera(camera)?;
    draft.working_space = profile.space;
    draft.camera_profile = Some(profile);
    Ok(())
}

impl Panel {
    pub(crate) fn switch_photo(&mut self) {
        self.draft = None;
    }
    fn draft_for(&self, id: PhotoId, saved: &Settings) -> Settings {
        match &self.draft {
            Some((other, base, draft)) if *other == id && base == saved => draft.clone(),
            _ => saved.clone(),
        }
    }
}

impl App {
    pub(crate) fn pro_tick(&mut self, ctx: &egui::Context) {
        let Some(job) = self.pro_ui.job.take() else {
            return;
        };
        let out = match job.result.try_recv() {
            Err(TryRecvError::Empty) => {
                self.pro_ui.job = Some(job);
                ctx.request_repaint_after(Duration::from_millis(125));
                return;
            }
            Err(_) => Err("色卡取样已中断".into()),
            Ok(r) => r,
        };
        let Some(photo) = self.photo().filter(|p| {
            p.id == job.photo
                && p.raw == job.original
                && self.pro_ui.draft_for(p.id, &p.raw) == job.pending
        }) else {
            self.note("照片或显影参数已更改，本次标定结果已丢弃".into());
            return;
        };
        let mut draft = job.pending;
        match out.and_then(|p| install(&mut draft, p, photo.capture.camera.as_deref())) {
            Ok(()) => {
                self.pro_ui.draft = Some((job.photo, job.original, draft));
                self.note("标定草稿已就绪，请检查误差并点击「应用显影」".into());
            }
            Err(e) => self.note(e),
        }
    }

    fn sample_chart(
        &mut self,
        ctx: &egui::Context,
        photo: PhotoId,
        original: &Settings,
        draft: &Settings,
    ) {
        let Some(shot) = rfd::FileDialog::new()
            .set_title("选择相机实拍的色卡图")
            .pick_file()
        else {
            return;
        };
        let Some(reference) = rfd::FileDialog::new()
            .set_title("选择同一排列的标准色卡图")
            .pick_file()
        else {
            return;
        };
        let settings = draft.clone();
        let (cols, rows, name) = (
            self.pro_ui.columns,
            self.pro_ui.rows,
            self.pro_ui.name.clone(),
        );
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        self.pro_ui.job = Some(Fit {
            photo,
            original: original.clone(),
            pending: draft.clone(),
            result: rx,
        });
        std::thread::spawn(move || {
            let _ = tx.send(fit_images(&shot, &reference, &settings, cols, rows, &name));
            repaint.request_repaint();
        });
    }

    fn calibration_controls(
        &mut self,
        ui: &mut egui::Ui,
        id: PhotoId,
        saved: &Settings,
        draft: &mut Settings,
        camera: Option<&str>,
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.label("相机标定");
            if ui
                .small_button("载入配置")
                .on_hover_text("读取标定 JSON，并切换到标定时使用的工作空间")
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("标定配置", &["json"])
                    .pick_file()
                {
                    if let Err(e) =
                        CameraProfile::load(&path).and_then(|p| install(draft, p, camera))
                    {
                        self.note(e);
                    }
                }
            }
            if draft.camera_profile.is_some() && ui.small_button("移除").clicked() {
                draft.camera_profile = None;
            }
        });
        if let Some(profile) = &mut draft.camera_profile {
            ui.label(egui::RichText::new(&profile.name).strong());
            ui.small(format!(
                "{} 块 · 误差 {:.2}% → {:.2}%",
                profile.samples,
                profile.rms_before * 100.,
                profile.rms_after * 100.
            ))
            .on_hover_text("拟合色块的线性 RGB 均方根误差，按 100% 强度计算。请另外拍摄样片复核。");
            if let Some(lights)=&mut profile.dual {
                ui.small(format!("暖光 {} K · 冷光 {} K / {}",lights.warm_kelvin,lights.cool_kelvin,lights.cool_name));
                ui.small(format!("冷光 {} 块 · 误差 {:.2}% → {:.2}%",lights.cool_samples,lights.cool_rms_before*100.,lights.cool_rms_after*100.));
                ui.add(egui::Slider::new(&mut lights.scene_kelvin,lights.warm_kelvin..=lights.cool_kelvin)
                    .suffix(" K").text("拍摄光源")).on_hover_text("按两个光源的倒色温混合校色矩阵，保持拍摄白平衡不变。");
                ui.horizontal_wrapped(|ui|{
                    if ui.small_button("暖光端").clicked(){lights.scene_kelvin=lights.warm_kelvin;}
                    if ui.small_button("中间值").clicked(){
                        let a=lights.warm_kelvin as u32;let b=lights.cool_kelvin as u32;
                        lights.scene_kelvin=((2*a*b+(a+b)/2)/(a+b)) as u16;
                    }
                    if ui.small_button("冷光端").clicked(){lights.scene_kelvin=lights.cool_kelvin;}
                });
            } else {
                ui.collapsing("添加第二种光源",|ui|{
                    ui.weak("当前配置作为暖光端。再选用同机身、同工作空间的冷光标定，两次拍摄应采用相同的显影设置。");
                    ui.horizontal_wrapped(|ui|{
                        ui.label("暖光");
                        ui.add(egui::DragValue::new(&mut self.pro_ui.warm_kelvin).range(1500..=25000).speed(25).suffix(" K"));
                        ui.label("冷光");
                        ui.add(egui::DragValue::new(&mut self.pro_ui.cool_kelvin).range(1500..=25000).speed(25).suffix(" K"));
                    });
                    if ui.button("载入冷光配置…").clicked() {
                        if let Some(path)=rfd::FileDialog::new().add_filter("单光源标定",&["json"]).pick_file(){
                            let warm=self.pro_ui.warm_kelvin;
                            let cool=self.pro_ui.cool_kelvin;
                            match CameraProfile::load(&path).and_then(|p|profile.clone().pair(warm,&p,cool,warm)){
                                Ok(next)=>{*profile=next;self.note("双光源已就绪。调整拍摄光源后应用显影，或另存配置。".into());},
                                Err(e)=>self.note(e),
                            }
                        }
                    }
                });
            }
            ui.add(
                egui::Slider::new(&mut profile.strength, 0..=100)
                    .text("标定强度")
                    .suffix("%"),
            );
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("另存配置").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("相机配置", &["json"])
                        .set_file_name("camera.json")
                        .save_file()
                    {
                        match profile.save_new(&path) {
                            Ok(file) => self.note(format!("标定配置已保存 · {}", file.display())),
                            Err(e) => self.note(e),
                        }
                    }
                }
                ui.collapsing("矩阵", |ui| {
                    ui.small(profile.camera.as_deref().unwrap_or("未绑定机身"));
                    for [a, b, c] in profile.effective_matrix() {
                        ui.monospace(format!("{a:.3} {b:.3} {c:.3}"));
                    }
                });
            });
        }
        ui.collapsing("用色卡创建标定", |ui| {
            ui.weak("先将实拍图和标准图裁成同方向的规则网格。每格取正中 40% 区域。");
            ui.horizontal_wrapped(|ui| {
                ui.label("列");
                ui.add(egui::DragValue::new(&mut self.pro_ui.columns).range(2..=64));
                ui.label("行");
                ui.add(egui::DragValue::new(&mut self.pro_ui.rows).range(2..=64));
            });
            ui.add(
                egui::TextEdit::singleline(&mut self.pro_ui.name)
                    .char_limit(64)
                    .hint_text("机身与光源")
                    .desired_width(ui.available_width()),
            );
            ui.horizontal_wrapped(|ui| {
                if ui.button("实拍图 + 标准图").clicked() {
                    self.sample_chart(ui.ctx(), id, saved, draft);
                }
                if ui.small_button("读取色块 JSON").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("RGB 色块样本", &["json"])
                        .pick_file()
                    {
                        if let Err(e) = Chart::load(&path)
                            .and_then(|c| c.fit())
                            .and_then(|p| install(draft, p, camera))
                        {
                            self.note(e);
                        }
                    }
                }
            });
        });
    }

    pub(crate) fn pro_panel(&mut self, ui: &mut egui::Ui, search: bool) {
        let Some(photo) = self.photo() else {
            if self.pro_ui.expand || search {
                ui.weak("导入照片以使用专业显影");
            }
            return;
        };
        let (id, saved, pending, camera) = (
            photo.id,
            photo.raw.clone(),
            photo.raw_pending(),
            photo.capture.camera.clone(),
        );
        let mut draft = self.pro_ui.draft_for(id, &saved);
        let changes = [
            saved.working_space != ColorSpace::Srgb,
            saved.camera_profile.is_some(),
            saved.linear_ev != 0.,
            saved.linear_chroma != 0,
        ]
        .iter()
        .filter(|x| **x)
        .count();
        let busy = pending
            || self.pro_ui.job.is_some()
            || self.ai_running()
            || self.ai_pending.is_some()
            || self.layer_scope.is_some();
        let mut apply = false;
        let (_, reset, _) = widgets::section_header_with_reset(
            ui,
            "pro-development",
            "专业显影",
            None,
            changes,
            self.pro_ui.expand || changes > 0,
            search,
            |ui| {
                if pending {
                    ui.weak("正在重新显影…");
                }
                if self.pro_ui.job.is_some() {
                    ui.weak("正在取样和拟合色卡…");
                }
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("工作空间");
                        egui::ComboBox::from_id_salt("working-rgb")
                            .selected_text(draft.working_space.label())
                            .width(125.)
                            .show_ui(ui, |ui| {
                                for s in ColorSpace::ALL {
                                    ui.add_enabled_ui(
                                        draft.camera_profile.as_ref().is_none_or(|p| p.space == s),
                                        |ui| {
                                            ui.selectable_value(
                                                &mut draft.working_space,
                                                s,
                                                s.label(),
                                            );
                                        },
                                    )
                                    .response
                                    .on_disabled_hover_text("请先移除此空间下的相机标定");
                                }
                            });
                    });
                    ui.add(
                        egui::Slider::new(&mut draft.linear_ev, -5.0..=5.0)
                            .step_by(0.05)
                            .fixed_decimals(2)
                            .text("线性曝光"),
                    )
                    .on_hover_text("每增加 1 EV，线性 RGB 乘以 2");
                    ui.add(
                        egui::Slider::new(&mut draft.linear_chroma, -100..=100).text("线性色度"),
                    )
                    .on_hover_text("以工作空间的亮度为轴调整色度");
                    self.calibration_controls(ui, id, &saved, &mut draft, camera.as_deref());
                    let edited = saved != draft;
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(edited, egui::Button::new("应用显影"))
                            .clicked()
                        {
                            apply = true;
                        }
                        if ui
                            .add_enabled(edited, egui::Button::new("放弃草稿"))
                            .clicked()
                        {
                            draft = saved.clone();
                        }
                    });
                    if edited {
                        ui.weak("应用后更新画布并记入历史。切图会放弃草稿。");
                    }
                });
                ui.separator();
                let output = self.color_space;
                let depth = if self.format == Format::Tiff && self.tiff16
                    || self.format == Format::Psd && self.psd16 { 16 } else { 8 };
                self.monitor_controls(ui);
                ui.small(format!("输出 {} {} 位 · {}", output.label(), depth,self.format.name()));
                let synced = output == saved.working_space && depth == 16;
                if ui.add_enabled(!busy && saved == draft && !(synced && self.format == Format::Psd),
                    egui::Button::new("输出设为同色域 16 位 PSD"))
                    .on_hover_text("全局导出设置。保留现有尺寸限制，编辑宽色域图层时建议保持相同工作空间。")
                    .clicked() {
                    self.format = Format::Psd;
                    self.psd16 = true;
                    self.color_space = saved.working_space;
                    self.mark_autosave_dirty();
                    self.note(format!("全局导出已设为 {} · 16 位 PSD",self.color_space.label()));
                }
                if ui
                    .add_enabled(
                        !busy && saved == draft && !(synced && self.format == Format::Tiff),
                        egui::Button::new("输出设为同色域 16 位 TIFF"),
                    )
                    .on_hover_text(
                        "全局导出设置，以当前照片已应用的工作空间为准。保留现有尺寸限制。",
                    )
                    .clicked()
                {
                    self.format = Format::Tiff;
                    self.tiff16 = true;
                    self.color_space = saved.working_space;
                    self.mark_autosave_dirty();
                    self.note(format!(
                        "全局导出已设为 {} · 16 位 TIFF",
                        self.color_space.label()
                    ));
                }
                let m = self.preview.metrics();
                if m.timed > 0 {
                    ui.small(format!("预览耗时 {:.1} ms · 均值 {:.1} ms",m.last_us as f64/1000.,m.total_us as f64/(m.timed as f64*1000.)))
                    .on_hover_text(format!("本次会话已计时 {} 帧，峰值 {:.1} ms。包含主预览渲染与屏幕转换，不含排队、文件解码和上传纹理。",m.timed,m.peak_us as f64/1000.));
                }
            },
        );
        if reset && !busy {
            draft = saved.sensor_only();
            apply = true;
        }
        if apply && draft != saved {
            match draft.validate().and_then(|_| match &draft.camera_profile {
                Some(p) => p.check_camera(camera.as_deref()),
                None => Ok(()),
            }) {
                Ok(()) => {
                    self.edit_current("专业显影", false, |p| p.raw = draft);
                    self.pro_ui.draft = None;
                    return;
                }
                Err(e) => self.note(e),
            }
        }
        self.pro_ui.draft = Some((id, saved, draft));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drafts_only_follow_the_same_photo_and_recipe() {
        let saved = Settings::default();
        let changed = Settings {
            working_space: ColorSpace::DisplayP3,
            linear_ev: 0.25,
            ..Default::default()
        };
        let ui = Panel {
            draft: Some((PhotoId(7), saved.clone(), changed.clone())),
            ..Default::default()
        };
        assert_eq!(ui.draft_for(PhotoId(7), &saved), changed);
        assert_eq!(ui.draft_for(PhotoId(8), &saved), saved);
        let mut new = saved.clone();
        new.linear_ev = 0.5;
        assert_eq!(ui.draft_for(PhotoId(7), &new), new);
    }
}
