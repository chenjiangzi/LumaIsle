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
#[derive(Default)]
pub(crate) struct Development {
    task: Option<Rebuild>,
    draft: Option<(PhotoId, Settings, Settings)>,
    master: Option<Receiver<Result<PathBuf, String>>>,
    pub expand: bool,
    master_space: Option<io::ColorSpace>,
    model_info: String,
}

impl Photo {
    pub(crate) fn raw_pending(&self) -> bool {
        self.is_raw && self.raw != self.developed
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
                Err(_) => Err("RAW 显影中断".into()),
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
                        self.note(format!("RAW 显影失败，已保留上次画面。{e}"));
                    }
                    Ok(out) => {
                        photo.base = out.base;
                        photo.thumbnail = Some(out.thumbnail);
                        photo.source_dims = out.source_dims;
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
                            self.status = "RAW 显影完成".into();
                        }
                    }
                }
            }
        }
        let Some(photo) = self.photo().filter(|p| p.raw_pending()) else {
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
        self.status = "正在显影 RAW，暂时保留上一版画面…".into();
        std::thread::spawn(move || {
            let _ = tx.send(
                io::load_edit(&source, &settings)
                    .map(|s| crate::loader::prepare_photo(source, std::sync::Arc::new(s))),
            );
            repaint.request_repaint();
        });
        ctx.request_repaint_after(Duration::from_millis(80));
    }

    pub(crate) fn raw_panel(&mut self, ui: &mut egui::Ui) {
        let Some(photo) = self.photo().filter(|p| p.is_raw) else {
            return;
        };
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
        let running = self.raw_ui.master.is_some();
        let mut apply = false;
        let mut save = false;
        let mut space = self
            .raw_ui
            .master_space
            .unwrap_or(io::ColorSpace::ProPhotoRgb);
        egui::CollapsingHeader::new(if pending {
            "RAW 显影  ·  处理中"
        } else if saved.neutral() {
            "RAW 显影"
        } else {
            "RAW 显影  ·  已应用"
        })
        .id_salt(("raw-panel", id.0))
        .default_open(self.raw_ui.expand || !saved.neutral())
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
                ui.add(egui::Slider::new(&mut draft.denoise, 0..=100).text("RAW 降噪"))
                    .on_hover_text("针对 RGB Bayer 传感器，在去马赛克之前抑制同色采样点的噪声。");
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
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("恢复默认").clicked() {
                        draft = Default::default();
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
