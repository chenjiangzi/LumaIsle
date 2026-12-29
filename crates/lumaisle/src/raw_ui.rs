//! Processing is asynchronous. A result may only replace the same photo
//! with the same requested development settings.
use crate::{
    gui::{App, Photo},
    preview::PhotoId,
};
use eframe::egui;
use lumacore::{io, raw::Settings};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

struct Rebuild {
    id: PhotoId,
    settings: Settings,
    rx: Receiver<Result<crate::loader::LoadedPhoto, String>>,
}
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct CameraRecipe {
    settings: Settings,
    #[serde(default)]
    bind_lens: bool,
}

type Recipes = std::collections::BTreeMap<String, CameraRecipe>;
fn recipes_file() -> Option<PathBuf> {
    crate::user_presets::default_path().map(|p| p.with_file_name("raw-defaults.json"))
}
fn read_recipes(path: &std::path::Path) -> Result<Recipes, String> {
    match std::fs::read(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Recipes::default()),
        Err(err) => Err(format!("读取机身默认设置失败，{err}")),
        Ok(b) => serde_json::from_slice(&b)
            .map_err(|_| "机身默认设置损坏，保留文件并停用自动套用".into()),
    }
}
fn update_recipe(
    path: &std::path::Path,
    key: &str,
    recipe: Option<CameraRecipe>,
) -> Result<Recipes, String> {
    let mut map = read_recipes(path)?;
    if let Some(recipe) = recipe {
        recipe.settings.validate()?;
        map.insert(key.to_owned(), recipe);
    } else {
        map.remove(key);
    }
    let bytes = serde_json::to_vec_pretty(&map).map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    crate::export::write_atomic(path, &bytes)?;
    Ok(map)
}
#[derive(Default)]
pub(crate) struct Development {
    cameras: Option<Result<Recipes, String>>,
    bind_lens: bool,
    task: Option<Rebuild>,
    draft: Option<(PhotoId, Settings, Settings)>,
    master: Option<Receiver<Result<PathBuf, String>>>,
    pub expand: bool,
    master_space: Option<io::ColorSpace>,
    model_info: String,
}

impl Development {
    fn recipe(&mut self, camera: &str) -> Result<Option<CameraRecipe>, String> {
        let stored = self.cameras.get_or_insert_with(|| {
            recipes_file().map_or_else(|| Ok(Recipes::new()), |p| read_recipes(&p))
        });
        match stored {
            Err(e) => Err(e.clone()),
            Ok(map) => Ok(map.get(camera).cloned()),
        }
    }

    /// New GUI imports only. Never use a manifest-supplied camera name to
    /// choose a DCP. Explicit projects, catalog edits and recovery win.
    pub(crate) fn configure(&mut self, photo: &mut Photo) -> Result<(), String> {
        if !photo.is_raw {
            return Ok(());
        }
        let Some(camera) = photo.capture.camera.as_deref() else {
            return Ok(());
        };
        let Some(profile) = self.recipe(camera)? else {
            return Ok(());
        };
        profile.settings.validate()?;
        if let Some(calibration)=profile.settings.camera_profile.as_ref().filter(|p|p.strength>0) {
            calibration.check_camera(Some(camera))?;
        }
        if profile.settings.dcp.as_ref().is_some_and(|v| !v.is_file()) {
            return Err(format!("{} 的默认 DCP 不可用，本次保留机身显影", camera));
        }
        if profile.settings.neural > 0 && lumacore::raw::neural_model().is_none() {
            return Err("机身默认所需 RawNIND 未安装，本次保留机身显影".into());
        }
        photo.raw = profile.settings;
        if profile.bind_lens {
            photo.crop.lumix_mm = u16::MAX;
            photo.crop.lumix_tca = true;
            photo.crop.lumix_aperture = u16::MAX;
            photo.crop.bind_lens(&photo.path);
        }
        Ok(())
    }
}

impl Photo {
    pub(crate) fn raw_pending(&self) -> bool {
        self.raw != self.developed
    }
}

impl App {
    pub(crate) fn raw_tick(&mut self, ctx: &egui::Context) {
        if let Some(rx) = self.raw_ui.master.take() {
            match rx.try_recv() {
                Ok(Ok(p)) => self.note(format!("RAW 母版已导出 · {}", p.display())),
                Ok(Err(e)) => self.note(format!("RAW 母版导出失败，{e}")),
                Err(TryRecvError::Empty) => {
                    self.raw_ui.master = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(150));
                }
                Err(_) => self.note("RAW 母版导出中断".into()),
            }
        }
        if let Some(job) = self.raw_ui.task.take() {
            let result = match job.rx.try_recv() {
                Err(TryRecvError::Empty) => {
                    self.raw_ui.task = Some(job);
                    ctx.request_repaint_after(Duration::from_millis(80));
                    return;
                }
                Ok(r) => r,
                Err(_) => Err("显影中断".into()),
            };
            if let Some(photo) = self
                .photos
                .iter_mut()
                .find(|p| p.id == job.id && p.raw == job.settings)
            {
                match result {
                    Err(e) => {
                        photo.raw = photo.developed.clone();
                        photo.mark_recipe_dirty();
                        self.raw_ui.draft = None;
                        self.mark_autosave_dirty();
                        self.note(format!("显影失败，已保留上次画面。{e}"));
                    }
                    Ok(out) => {
                        photo.base = out.base;
                        photo.thumbnail = Some(out.thumbnail);
                        photo.source_dims = out.source_dims;
                        let working_space=job.settings.working_space;
                        photo.developed = job.settings;
                        photo.source_rev += 1;
                        photo.mark_recipe_dirty();
                        photo.base_texture = None;
                        photo.last_error = None;
                        self.thumb_pool.remove(job.id);
                        self.face_cache.remove(&job.id);
                        if self.photo().is_some_and(|p| p.id == job.id) {
                            self.preview.invalidate_for_photo(Some(job.id));
                            self.preset_thumbs_worker.cancel();
                            self.preset_thumbs.clear();
                            self.preset_thumbs_pending.clear();
                            self.preset_thumbs_for = None;
                            self.preset_thumbs_luts_for = None;
                            self.status = format!("显影完成 · {}",working_space.label());
                        }
                    }
                }
            }
        }
        let Some(photo) = self
            .photo()
            .filter(|p| p.raw_pending())
            .or_else(|| self.photos.iter().find(|p| p.raw_pending()))
        else {
            return;
        };
        let (id, source, settings) = (photo.id, photo.path.clone(), photo.raw.clone());
        let (tx, rx) = mpsc::channel();
        self.raw_ui.task = Some(Rebuild {
            id,
            settings: settings.clone(),
            rx,
        });
        let repaint = ctx.clone();
        self.status = format!("正在显影 · {}，暂时保留上一版画面…",settings.working_space.label());
        std::thread::spawn(move || {
            let _ = tx.send(
                io::load_edit(&source, &settings)
                    .and_then(|s| {
                        let mut out=crate::loader::prepare_photo(source,std::sync::Arc::new(s));
                        if settings.working_space!=io::ColorSpace::Srgb {
                            out.thumbnail=crate::preview::PreviewFrame::from_working(
                                &out.base.fit_within(crate::loader::THUMB_EDGE),settings.working_space)?;
                        }
                        Ok(out)
                    }),
            );
            repaint.request_repaint();
        });
        ctx.request_repaint_after(Duration::from_millis(80));
    }

    pub(crate) fn raw_panel(&mut self, ui: &mut egui::Ui) {
        let Some(photo) = self.photo().filter(|p| p.is_raw) else {
            return;
        };
        let shooting = photo.shooting();
        let camera = photo.capture.camera.clone();
        let (id, input, saved, pending) = (
            photo.id,
            photo.path.clone(),
            photo.raw.clone(),
            photo.raw_pending(),
        );
        let mut draft = match &self.raw_ui.draft {
            Some((key, original, edit)) if *key == id && original == &saved => edit.clone(),
            _ => {
                self.raw_ui.model_info.clear();
                saved.clone()
            }
        };
        let profile = camera.as_deref().map(|name| self.raw_ui.recipe(name));
        let running = self.raw_ui.master.is_some();
        let mut apply = false;
        let mut save = false;
        let mut space = self
            .raw_ui
            .master_space
            .unwrap_or(io::ColorSpace::ProPhotoRgb);
        egui::CollapsingHeader::new(if pending {
            "RAW 显影  ·  处理中"
        } else if saved.sensor_only().neutral() {
            "RAW 显影"
        } else {
            "RAW 显影  ·  已应用"
        })
        .id_salt(("raw-panel", id.0))
        .default_open(self.raw_ui.expand || !saved.sensor_only().neutral())
        .show(ui, |ui| {
            ui.add_enabled_ui(!pending, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("白平衡");
                    let shot = draft.kelvin == 0;
                    if ui.selectable_label(shot, "拍摄值").clicked() {
                        draft.kelvin = 0;
                        draft.tint = 0;
                    }
                    if ui.selectable_label(!shot, "自定义").clicked() && shot {
                        draft.kelvin = 5500;
                    }
                });
                if draft.kelvin != 0 {
                    ui.add(
                        egui::Slider::new(&mut draft.kelvin, 2500..=12000)
                            .step_by(50.)
                            .text("色温 K"),
                    );
                }
                ui.add(egui::Slider::new(&mut draft.tint, -100..=100).text("色调"));
                ui.add(
                    egui::Slider::new(&mut draft.exposure_ev, -5.0..=5.)
                        .step_by(0.05)
                        .text("曝光 EV"),
                );
                ui.add(egui::Slider::new(&mut draft.recovery, 0..=100).text("高光恢复"));
                if ui
                    .add(egui::Slider::new(&mut draft.denoise, 0..=100).text("快速 RAW 降噪"))
                    .on_hover_text("在去马赛克之前抑制同色采样点的噪声。")
                    .changed()
                {
                    draft.neural = 0;
                }
                ui.collapsing("Bayer 传感器标定",|ui|{
                    ui.horizontal_wrapped(|ui|{
                        ui.label("去马赛克");
                        ui.selectable_value(&mut draft.bilinear,false,"PPG");
                        ui.selectable_value(&mut draft.bilinear,true,"双线性");
                    });
                    ui.weak("相对机身黑白电平调整，单位 DN。每个通道保留自己的基础标定值。");
                    ui.add(egui::Slider::new(&mut draft.black_offset,-512..=512).text("黑偏移"));
                    ui.add(egui::Slider::new(&mut draft.white_offset,-8192..=8192).text("白偏移"));
                    if ui.small_button("还原传感器设置").clicked(){
                        draft.black_offset=0;draft.white_offset=0;draft.bilinear=false;
                    }
                });
                if let Some(hint) = shooting.denoise_hint(draft.exposure_ev) {
                    ui.horizontal_wrapped(|ui| {
                        ui.small(format!("ISO {} · 建议 {}",shooting.iso.unwrap_or_default(),hint)).on_hover_text(shooting.description());
                        if ui.small_button("按感光度设定").on_hover_text("用 ISO、快门时间和 RAW 曝光补偿估算起步值。沿用已经启用的降噪模式，默认用快速降噪。").clicked(){
                            if draft.neural>0{draft.neural=hint;draft.denoise=0;}else{draft.denoise=hint;}
                        }
                    });
                }
                let available = lumacore::raw::neural_model().is_some();
                if ui
                    .add_enabled(
                        available || draft.neural > 0,
                        egui::Slider::new(&mut draft.neural, 0..=100).text("RAW AI 降噪"),
                    )
                    .on_disabled_hover_text("请安装 RawNIND Bayer 模型")
                    .changed()
                {
                    draft.denoise = 0;
                }
                if draft.neural > 0 {
                    ui.weak(
                        "RawNIND 同时降噪和去马赛克，取代快速 RAW 降噪。原尺寸处理会延长等待时间。",
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("选择 DCP…").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("相机色彩配置", &["dcp"])
                            .pick_file()
                        {
                            match lumacore::raw::profile_info(&p) {
                                Ok(info) => {
                                    draft.dcp = Some(p);
                                    self.raw_ui.model_info = info;
                                }
                                Err(e) => self.note(e),
                            }
                        }
                    }
                    if ui
                        .selectable_label(draft.dcp.is_none(), "机身默认")
                        .clicked()
                    {
                        draft.dcp = None;
                        draft.look = false;
                        self.raw_ui.model_info.clear();
                    }
                });
                if let Some(path) = &draft.dcp {
                    ui.label(path.file_name().unwrap_or_default().to_string_lossy())
                        .on_hover_text(path.display().to_string());
                    if !self.raw_ui.model_info.is_empty() {
                        ui.small(&self.raw_ui.model_info);
                    }
                    ui.checkbox(&mut draft.look, "使用配置的风格表与曲线");
                }
                if let (Some(camera),Some(profile)) = (&camera,&profile){
                    ui.collapsing(format!("机身默认 · {camera}"),|ui|{
                        if let Err(message)=profile{ui.weak(message);return;}
                        let recipe=profile.as_ref().ok().and_then(|r|r.as_ref());
                        if let Some(active)=recipe{
                            ui.horizontal_wrapped(|ui|{
                                if ui.small_button("取回设置").clicked(){
                                    draft=active.settings.clone();self.raw_ui.bind_lens=active.bind_lens;
                                }
                                ui.weak(if active.bind_lens{"已启用 · 自动匹配镜头"}else{"已启用"});
                            });
                        }
                        ui.checkbox(&mut self.raw_ui.bind_lens,"新导入时自动匹配镜头");
                        ui.weak("保存已应用的显影设置，含白平衡、曝光、降噪和 DCP。仅影响后续导入的同型号 RAW。");
                        ui.horizontal_wrapped(|ui|{
                            let set=ui.add_enabled(draft==saved,egui::Button::new("设为默认")).on_disabled_hover_text("先应用显影，核对效果后保存").clicked();
                            let remove=ui.add_enabled(recipe.is_some(),egui::Button::new("清除默认")).clicked();
                            if set||remove{
                                let value=set.then(||CameraRecipe{settings:saved.clone(),bind_lens:self.raw_ui.bind_lens});
                                let result=recipes_file().ok_or_else(||"找不到设置目录".to_string())
                                  .and_then(|p|update_recipe(&p,camera,value));
                                match result{
                                    Ok(map)=>{
                                        self.raw_ui.cameras=Some(Ok(map));
                                        self.note(if set{"已保存此机型默认值"}else{"已清除此机型默认值"}.into());
                                    }
                                    Err(e)=>self.note(e),
                                }
                            }
                        });
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("恢复默认").clicked() {
                        draft = draft.clone().for_source(false);
                    }
                    apply = ui
                        .add_enabled(saved != draft, egui::Button::new("应用显影"))
                        .clicked();
                });
            });
            if pending {
                ui.spinner();
            } else if saved != draft {
                ui.weak("应用后更新预览和导出，可撤销。");
            }
            ui.separator();
            ui.weak("16 位 TIFF 母版只包含 RAW 显影，跳过裁切和后期修图。");
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("master-space")
                    .width(116.)
                    .selected_text(space.label())
                    .show_ui(ui, |ui| {
                        use io::ColorSpace::*;
                        for v in [Srgb, DisplayP3, AdobeRgb, ProPhotoRgb] {
                            ui.selectable_value(&mut space, v, v.label());
                        }
                    });
                save = ui
                    .add_enabled(
                        !running && !pending && saved == draft,
                        egui::Button::new(if running {
                            "写入中…"
                        } else {
                            "保存母版"
                        }),
                    )
                    .clicked();
            });
        });
        self.raw_ui.master_space = Some(space);
        self.raw_ui.draft = Some((id, saved.clone(), draft.clone()));
        if apply {
            self.edit_current("RAW 显影", false, |p| p.raw = draft);
        }
        if save {
            let name = format!(
                "{}-RAW.tiff",
                input.file_stem().unwrap_or_default().to_string_lossy()
            );
            if let Some(output) = rfd::FileDialog::new()
                .add_filter("16 位 TIFF", &["tiff", "tif"])
                .set_file_name(name)
                .save_file()
            {
                if io::Format::from_path(&output) != Some(io::Format::Tiff) {
                    self.note("请使用 TIFF 扩展名".into());
                    return;
                }
                let (tx, rx) = mpsc::channel();
                self.raw_ui.master = Some(rx);
                ui.ctx().request_repaint();
                std::thread::spawn(move || {
                    let _ = tx.send(
                        io::raw_master(&input, &saved, space)
                            .and_then(|bytes| lumacore::batch::write_new_output(&output, &bytes)),
                    );
                });
            }
        }
    }
}

#[cfg(test)]
mod camera_tests {
    use super::*;
    #[test]
    fn exact_camera_update_keeps_sibling_and_corrupt_files() {
        let dir = std::env::temp_dir().join(format!("lumaisle-raw-recipe-{}", std::process::id()));
        let file = dir.join("settings.json");
        assert!(!file.exists());
        let recipe = CameraRecipe {
            settings: Settings {
                kelvin: 5000,
                ..Default::default()
            },
            bind_lens: true,
        };
        update_recipe(&file, "DC-S5", Some(recipe.clone())).unwrap();
        update_recipe(&file, "DC-S5M2", Some(Default::default())).unwrap();
        let mut dev = Development {
            cameras: Some(read_recipes(&file)),
            ..Default::default()
        };
        assert_eq!(dev.recipe("DC-S5").unwrap(), Some(recipe));
        assert_eq!(dev.recipe("DC-S").unwrap(), None);
        let map = update_recipe(&file, "DC-S5", None).unwrap();
        assert_eq!(map.keys().next().unwrap(), "DC-S5M2");
        std::fs::write(&file, b"bad config").unwrap();
        assert!(update_recipe(&file, "DC-S5", Some(Default::default())).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"bad config");
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
