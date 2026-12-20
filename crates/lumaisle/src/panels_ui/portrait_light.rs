//! Local portrait lighting, including asynchronous, photo-bound metering.
use super::{egui, App, Arc};
use crate::{preview::PhotoId, runtime::ModelRegistry};
use lumacore::{
    image::ImageF,
    lighting::{LightProfile, FACE_KEYS, MATCH_KEYS, SPLIT_KEYS},
    params::Params,
};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
};

pub(crate) struct MeterTask {
    photo: PhotoId,
    source: u64,
    version: u64,
    rx: Receiver<Result<LightProfile, String>>,
}

enum Input {
    Path(PathBuf),
    Shared(Arc<ImageF>),
}

impl App {
    fn measure_reference(&mut self, ctx: &egui::Context, input: Input) {
        if self.light_task.is_some() {
            return;
        }
        let Some(p) = self.photo() else { return };
        let (tx, rx) = mpsc::channel();
        self.light_task = Some(MeterTask {
            photo: p.id,
            source: p.source_rev,
            version: p.recipe_gen,
            rx,
        });
        self.status = "正在本机测量参考光线…".into();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let image = match input {
                    Input::Path(path) => Arc::new(lumacore::io::load(&path)?.img),
                    Input::Shared(img) => img,
                };
                LightProfile::measure(
                    &image,
                    ModelRegistry::global()
                        .bg_model
                        .as_deref()
                        .map(|v| v.as_path()),
                )
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub(crate) fn poll_meter(&mut self, ctx: &egui::Context) {
        let Some(task) = self.light_task.take() else {
            return;
        };
        if self.photo().is_none_or(|p| {
            p.id != task.photo || p.source_rev != task.source || p.recipe_gen != task.version
        }) {
            self.status = "照片或参数已改变，已取消这次参考测光".into();
            return;
        }
        match task.rx.try_recv() {
            Err(TryRecvError::Empty) => {
                self.light_task = Some(task);
                ctx.request_repaint_after(std::time::Duration::from_millis(160));
            }
            Err(TryRecvError::Disconnected) => {
                self.status = "测光任务中断，请重新选择参考图".into()
            }
            Ok(Err(e)) => self.status = format!("参考测光未应用 · {e}"),
            Ok(Ok(profile)) => {
                self.edit_current("匹配参考光线", false, |p| {
                    p.params.light_profile = Some(profile);
                    if p.params.light_match_strength <= 0. {
                        p.params.light_match_strength = 60.;
                    }
                    if !profile.has_regions() {
                        p.params.light_match_regions = 0.;
                    }
                });
                self.status = format!("已匹配参考光线 · {} · 可撤销", profile.direction());
            }
        }
    }

    fn light_reset(&mut self, ui: &mut egui::Ui, keys: &[&str], label: &str) {
        if ui.small_button("复位本组").clicked() {
            self.edit_current(label, false, |p| {
                let d = Params::default();
                for k in keys {
                    p.params.set_f32(k, d.get_f32(k));
                }
                if keys == MATCH_KEYS {
                    p.params.light_profile = None;
                }
            });
        }
    }
    fn face_lamp(&mut self, ui: &mut egui::Ui) {
        let Some(photo) = self.photo() else { return };
        let count = photo.detected_faces.len();
        let target = photo.active_face_idx;
        let probing = self.faces_task.is_some();
        let label = match target {
            Some(i) => format!("目标  #{} / {count}", i + 1),
            None if photo.anchors.is_some() => "按当前锚点定位".into(),
            None if photo.faces_probed && count == 0 => "未检测到人脸".into(),
            _ => "默认最大脸".into(),
        };
        ui.horizontal_wrapped(|ui| {
            ui.weak(label);
            if ui
                .add_enabled(
                    !probing,
                    egui::Button::new(if probing {
                        "识别中…"
                    } else {
                        "选择人脸"
                    })
                    .small(),
                )
                .clicked()
            {
                self.face_select_mode = true;
                self.start_faces_detect();
            }
            if count > 1 {
                for n in 0..count {
                    if ui
                        .selectable_label(target == Some(n), format!("#{}", n + 1))
                        .clicked()
                    {
                        self.select_detected_face(n);
                    }
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (k, angle) in [
                ("左侧", 180.),
                ("左上", 135.),
                ("上方", 90.),
                ("右上", 45.),
                ("右侧", 0.),
            ] {
                if ui
                    .small_button(k)
                    .on_hover_text("设置照入方向，首次开启补光强度 45")
                    .clicked()
                {
                    self.edit_current("调整五官光向", false, |p| {
                        p.params.face_light_angle = angle;
                        if p.params.face_light_strength <= 0. {
                            p.params.face_light_strength = 45.;
                        }
                    });
                }
            }
        });
    }

    fn split_lamp(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (name, subject, bg, auto) in [
                ("逆光补偿", 0., 0., 65.),
                ("压暗背景", 0., -25., 0.),
                ("突出人物", 24., -16., 0.),
            ] {
                if ui.small_button(name).clicked() {
                    self.edit_current(name, false, |p| {
                        p.params.subject_light_strength = subject;
                        p.params.background_light_strength = bg;
                        p.params.light_balance = auto;
                    });
                }
            }
        });
        ui.weak("作用于画面中全部人物，发丝边缘请放大检查。");
    }

    fn meter_ui(&mut self, ui: &mut egui::Ui) {
        let reference = self.photo().and_then(|p| p.reference.clone());
        let profile = self.photo().and_then(|p| p.params.light_profile);
        ui.horizontal_wrapped(|ui| {
            if self.light_task.is_some() {
                ui.spinner();
                ui.weak("测光中");
                if ui.small_button("取消").clicked() {
                    self.light_task = None;
                    self.status = "已取消测光".into();
                }
            } else {
                if ui
                    .small_button(if profile.is_some() {
                        "更换参考图…"
                    } else {
                        "选择参考图…"
                    })
                    .on_hover_text("仅在本机计算光线，工程只记录测光值。首次匹配强度为 60。")
                    .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter(
                            "参考照片",
                            &[
                                "jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff", "rw2", "dng",
                                "arw", "cr2", "nef",
                            ],
                        )
                        .pick_file()
                    {
                        self.measure_reference(ui.ctx(), Input::Path(path));
                    }
                }
                if let Some(img) = reference {
                    if ui.small_button("读取仿色图").clicked() {
                        self.measure_reference(ui.ctx(), Input::Shared(img));
                    }
                }
                if profile.is_some() {
                    self.light_reset(ui, MATCH_KEYS, "清除参考测光");
                }
            }
        });
        if let Some(m) = profile {
            let [low, mid, high] = m.levels();
            ui.weak(format!(
                "暗 {low}   中 {mid}   亮 {high}  ·  {}",
                m.direction()
            ));
            if let Some([a, b]) = m.region_medians() {
                ui.weak(format!("中间调   人物 {a}    背景 {b}"));
            } else {
                ui.weak("参考图分区不足，使用整图测光。");
            }
            if !m.has_neutral() {
                ui.weak("中性色不足，保留原图冷暖。");
            }
        } else {
            ui.weak("只在本机提取光线，工程保存测光值。");
        }
    }

    pub(super) fn portrait_lighting_ui(
        &mut self,
        ui: &mut egui::Ui,
        title: &str,
        keys: &[&str],
        all: bool,
        query: &str,
    ) -> bool {
        match title {
            "五官定向补光" => self.face_lamp(ui),
            "人物与背景分光" => self.split_lamp(ui),
            "参考光线匹配" => self.meter_ui(ui),
            _ => return false,
        }
        let Some(photo) = self.photo() else {
            return true;
        };
        let profile = photo.params.light_profile;
        let ready = profile.is_some() || photo.params.light_match_strength > 0.;
        let missing = profile.is_none()
            && photo.params.light_match_strength > 0.
            && photo.reference.is_none();
        if missing {
            ui.weak("缺少测光值，请重新测量或复位。");
            self.light_reset(ui, MATCH_KEYS, "清除参考测光");
        }
        for &key in keys {
            if !all && !Self::key_matches(key, query) {
                continue;
            }
            let enabled = keys != MATCH_KEYS
                || (ready
                    && match key {
                        "light_match_regions" => profile.is_some_and(|m| m.has_regions()),
                        "light_match_warmth" => profile.is_some_and(|m| m.has_neutral()),
                        _ => true,
                    });
            ui.add_enabled_ui(enabled, |ui| {
                self.param_slider(ui, key);
            });
        }
        if keys == FACE_KEYS {
            ui.weak("分区按补光强度生效，眼神光可单独调节。");
            self.light_reset(ui, keys, "复位五官补光");
        }
        if keys == SPLIT_KEYS {
            self.light_reset(ui, keys, "复位人物背景分光");
        }
        true
    }
}
