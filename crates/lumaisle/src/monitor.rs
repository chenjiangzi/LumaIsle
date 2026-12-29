//! Display-only colour management. Monitor profiles are machine-local.
//! Never save their path or transformed pixels in a photo or project.
use crate::{gui::App, preview::PreviewFrame};
use eframe::egui;
use lumacore::{image::ImageF, io::ColorSpace, working_rgb::DisplayProfile};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

pub type Profile = Option<Arc<DisplayProfile>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum Choice {
    #[default]
    System,
    Srgb,
    File(PathBuf),
}

fn storage() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.config_dir().join("lumaisle/monitor-v1.json"))
}

fn read_profile(path: &Path) -> Result<Arc<DisplayProfile>, String> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    let mut data = Vec::new();
    let f = File::open(path).map_err(|e| format!("无法打开显示器 ICC，{e}"))?;
    if !f.metadata().is_ok_and(|m| m.is_file() && m.len() <= LIMIT) {
        return Err("显示器 ICC 需为小于 16 MiB 的本地文件".into());
    }
    f.take(LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(|e| format!("无法读取显示器 ICC，{e}"))?;
    DisplayProfile::parse(&data).map(Arc::new)
}

#[cfg(windows)]
fn current(frame: &eframe::Frame) -> Result<PathBuf, String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr::null};
    use windows_sys::Win32::{
        Graphics::Gdi::{
            CreateDCW, DeleteDC, GetMonitorInfoW, MonitorFromWindow, MONITORINFOEXW,
            MONITOR_DEFAULTTONEAREST,
        },
        UI::ColorSystem::GetICMProfileW,
    };
    let handle = frame.window_handle().map_err(|_| "未取得窗口句柄")?;
    let RawWindowHandle::Win32(window) = handle.as_raw() else {
        return Err("未取得 Windows 窗口".into());
    };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    // SAFETY: the window is borrowed from this live frame. MONITORINFOEXW
    // starts with MONITORINFO. Its device name is NUL-terminated. The DC is
    // released before any error path, and no monitor settings are changed.
    unsafe {
        let monitor = MonitorFromWindow(window.hwnd.get() as _, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info.monitorInfo) == 0 {
            return Err("未能确定当前屏幕".into());
        }
        let device = info.szDevice.as_ptr();
        let dc = CreateDCW(device, device, null(), null());
        if dc.is_null() {
            return Err("无法读取显示器信息".into());
        }
        let ok = GetICMProfileW(dc, &mut len, buf.as_mut_ptr());
        DeleteDC(dc);
        if ok == 0 {
            return Err("当前屏幕未提供可用的 ICC".into());
        }
    }
    let end = buf
        .iter()
        .position(|&x| x == 0)
        .filter(|&n| n > 0)
        .ok_or("系统返回的 ICC 路径无效")?;
    Ok(PathBuf::from(OsString::from_wide(&buf[..end])))
}

#[cfg(not(windows))]
fn current(_: &eframe::Frame) -> Result<PathBuf, String> {
    Err("自动读取显示器 ICC 需要 Windows".into())
}

pub(crate) struct Monitor {
    choice: Choice,
    transient: bool,
    next_check: Option<Instant>,
    loaded: Option<(PathBuf, Option<SystemTime>)>,
    pub profile: Profile,
    label: String,
    fallback: bool,
}

impl Monitor {
    pub fn new(override_profile: Option<&Path>) -> Self {
        let choice = match override_profile {
            Some(p) if p.as_os_str().eq_ignore_ascii_case("srgb") => Choice::Srgb,
            Some(p) if p.as_os_str().eq_ignore_ascii_case("system") => Choice::System,
            Some(p) => Choice::File(p.to_path_buf()),
            None if cfg!(test) => Choice::Srgb,
            None => storage()
                .and_then(|p| fs::read(p).ok())
                .and_then(|v| serde_json::from_slice(&v).ok())
                .unwrap_or_default(),
        };
        Self {
            choice,
            transient: override_profile.is_some() || cfg!(test),
            next_check: None,
            loaded: None,
            profile: None,
            label: String::new(),
            fallback: false,
        }
    }

    fn choose(&mut self, choice: Choice) -> Result<(), String> {
        if let Choice::File(p) = &choice {
            read_profile(p)?;
        }
        if !self.transient {
            let path = storage().ok_or("无法保存显示器设置")?;
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            crate::export::write_atomic(
                &path,
                &serde_json::to_vec(&choice).map_err(|e| e.to_string())?,
            )?;
        }
        self.choice = choice;
        self.next_check = None;
        Ok(())
    }

    fn refresh(&mut self, frame: &eframe::Frame) -> bool {
        let now = Instant::now();
        let force = self.next_check.is_none();
        if !force && (self.choice == Choice::Srgb || self.next_check.is_some_and(|t| now < t)) {
            return false;
        }
        self.next_check = Some(now + Duration::from_secs(3));
        let path = match &self.choice {
            Choice::Srgb => {
                self.profile = None;
                self.loaded = None;
                self.label = "sRGB 预览".into();
                self.fallback = false;
                return true;
            }
            Choice::System => current(frame),
            Choice::File(p) => Ok(p.clone()),
        };
        let result = path.and_then(|file| {
            let stamp = fs::metadata(&file).and_then(|m| m.modified()).ok();
            let key = (file, stamp);
            if !force && self.loaded.as_ref() == Some(&key) {
                return Ok(false);
            }
            let profile = read_profile(&key.0)?;
            self.label = format!(
                "{} · {}",
                if self.choice == Choice::System {
                    "跟随屏幕"
                } else {
                    "指定 ICC"
                },
                key.0.file_name().unwrap_or_default().to_string_lossy()
            );
            self.loaded = Some(key);
            self.profile = Some(profile);
            self.fallback = false;
            Ok(true)
        });
        result.unwrap_or_else(|e| {
            let label = format!("已回退 sRGB · {e}");
            let changed = self.label != label;
            self.label = label;
            self.fallback = true;
            self.loaded = None;
            self.profile = None;
            changed
        })
    }
}

pub fn frame(img: &ImageF, working: ColorSpace, profile: &Profile) -> Result<PreviewFrame, String> {
    match profile {
        None => PreviewFrame::from_working(img, working),
        Some(p) => Ok(PreviewFrame::from_image_f(
            p.preview(img, working)?.as_ref(),
        )),
    }
}

impl App {
    pub(crate) fn monitor_update(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.monitor.choice != Choice::Srgb {
            // Re-check after moving to another screen even if no edit is in progress.
            ctx.request_repaint_after(Duration::from_secs(3));
        }
        if !self.monitor.refresh(frame) {
            return;
        }
        // No change to source_rev, recipe_gen, undo or analysis inputs.
        self.preview
            .invalidate_for_photo(self.photo().map(|p| p.id));
        for photo in &mut self.photos {
            photo.rendered_spec = None;
            photo.submitted_spec = None;
            photo.untouched_source = None;
            photo.untouched = None;
            photo.base_texture = None;
        }
        self.thumb_pool.set_display(self.monitor.profile.clone());
        self.preset_thumbs_worker.cancel();
        self.preset_thumbs.clear();
        self.preset_thumbs_pending.clear();
        self.preset_thumbs_for = None;
        self.preset_thumbs_luts_for = None;
        self.looks.refresh_cards();
        if let Some(trial) = &mut self.ai_pending {
            trial.thumbs = None;
        }
        self.note(format!("显示预览 · {}", self.monitor.label));
        ctx.request_repaint();
    }
    pub(crate) fn monitor_controls(&mut self, ui: &mut egui::Ui) {
        let mut selected = None;
        ui.horizontal_wrapped(|ui| {
            ui.label("屏幕校色");
            if ui
                .selectable_label(self.monitor.choice == Choice::System, "跟随系统")
                .clicked()
            {
                selected = Some(Choice::System);
            }
            if ui
                .selectable_label(self.monitor.choice == Choice::Srgb, "sRGB")
                .clicked()
            {
                selected = Some(Choice::Srgb);
            }
            if ui
                .selectable_label(matches!(self.monitor.choice, Choice::File(_)), "指定 ICC…")
                .clicked()
            {
                selected = rfd::FileDialog::new()
                    .add_filter("RGB 显示器配置", &["icc", "icm"])
                    .pick_file()
                    .map(Choice::File);
            }
        });
        if self.monitor.fallback {
            ui.colored_label(ui.visuals().warn_fg_color, &self.monitor.label);
        } else {
            ui.small(&self.monitor.label);
        }
        ui.weak("只校正本机预览，保留工程参数和导出颜色。");
        if let Some(choice) = selected {
            if let Err(e) = self.monitor.choose(choice) {
                self.note(e);
            }
            ui.ctx().request_repaint();
        }
    }
}
