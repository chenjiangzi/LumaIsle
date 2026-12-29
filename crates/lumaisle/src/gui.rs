//! Main legacy-aligned Studio UI: workspace chrome, canvas (zoom/pan, split A/B,
//! interactive crop, liquify brush, multi-face & anchor overlays), filmstrip with ratings,
//! color tags, filtering & right-click menus, global shortcuts, project persistence, and
//! non-blocking preview/loader/export workers.

use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Vec2};
use lumacore::{
    batch::{self, BatchOptions},
    crop::Crop,
    cube::CubeLut,
    image::ImageF,
    io::{self, ExportSettings, Format},
    liquify::{BrushKind, BrushStroke, Liquify, Push},
    params::Params,
    reshape::Anchors,
};

use crate::{
    cli::GuiArgs,
    glass::{self, GlassKind, PhotoAmbient},
    histogram::{Histogram, HistogramChannels},
    motion::{self, SpringConfig},
    preset_covers::PresetCoverCache,
    preset_thumbs::{PresetThumbWorker, ThumbBatchRequest, ThumbItem, ThumbReady},
    preview::{
        PhotoId, PreviewRequest, PreviewStatus, PreviewWorker, QueueState, RenderSpec,
        UntouchedUpdate,
    },
    theme::{self, Icon, ThemeMode},
    user_presets::UserPresetStore,
    widgets,
};

/// Long edge of the image the window shows. Export always uses the full image.
pub(crate) const PREVIEW_EDGE: usize = 1100;
const PREVIEW_SETTLE: Duration = Duration::from_millis(100);

/// Sentinel index when photos exist but the active filmstrip filter hides all of them.
pub(crate) const NO_CURRENT_PHOTO: usize = usize::MAX;

/// Right-rail workspaces matching legacy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RailTab {
    Portrait,
    Color,
    Filters,
    Background,
    Cloth,
    Crop,
    Packs,
    History,
    Looks,
    Repair,
}

impl RailTab {
    pub(crate) fn title(self) -> &'static str {
        match self {
            RailTab::Portrait => "人像处理",
            RailTab::Color => "色彩调整",
            RailTab::Filters => "滤镜列表",
            RailTab::Background => "背景编辑",
            RailTab::Cloth => "衣服美化",
            RailTab::Crop => "裁切工具",
            RailTab::Packs => "扩展包",
            RailTab::History => "编辑历史",
            RailTab::Looks => "智能候选",
            RailTab::Repair => "手动修复",
        }
    }

    fn from_panel_arg(panel: Option<&str>, focus: Option<u8>) -> Self {
        if let Some(raw) = panel.map(str::trim) {
            match raw {
                "背景编辑" | "证件照换背景" | "祛除背景瑕疵" => return RailTab::Background,
                "衣服美化" | "衣服调整" | "衣服" => return RailTab::Cloth,
                "滤镜列表" | "经典 LUT" | "LUT" | "富士胶片" | "柯达胶片" | "电影胶片" => return RailTab::Filters,
                "裁切" | "裁切工具" => return RailTab::Crop,
                "扩展包" => return RailTab::Packs,
                "历史" | "编辑历史" | "history" => return RailTab::History,
                "智能候选" | "智能调色" | "looks" => return RailTab::Looks,
                "修复" | "手动修复" | "智能消除" | "点选路人" | "光影画笔" => return RailTab::Repair,
                "风光修图" | "本机风光" | "一键祛雾" | "风光" => return RailTab::Color,
                "专业显影" | "相机标定" | "屏幕校色" | "双光源" | "RAW" | "示波器" | "波形" | "分量" | "点颜色" | "深度范围" | "色彩" | "色彩调整" | "色彩调节" => return RailTab::Color,
                "人像" | "人像处理" => return RailTab::Portrait,
                _ => {}
            }
        }
        match focus {
            Some(4) => RailTab::Background,
            Some(3) => RailTab::Color,
            Some(g) if g >= 14 => RailTab::Color,
            _ => RailTab::Portrait,
        }
    }

    fn legacy_panel_tab(self) -> usize {
        match self {
            RailTab::Portrait | RailTab::Background | RailTab::Cloth | RailTab::Repair => 0,
            RailTab::Color | RailTab::Filters | RailTab::Looks => 1,
            RailTab::Crop => 2,
            RailTab::Packs | RailTab::History => 3,
        }
    }
}

/// legacy filmstrip color tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ColorTag {
    Red,
    Yellow,
    Green,
    Blue,
    Purple,
}

impl ColorTag {
    pub(crate) const ALL: [ColorTag; 5] = [
        ColorTag::Red,
        ColorTag::Yellow,
        ColorTag::Green,
        ColorTag::Blue,
        ColorTag::Purple,
    ];

    pub(crate) fn key(self) -> &'static str {
        match self {
            ColorTag::Red => "red",
            ColorTag::Yellow => "yellow",
            ColorTag::Green => "green",
            ColorTag::Blue => "blue",
            ColorTag::Purple => "purple",
        }
    }

    pub(crate) fn from_key(s: &str) -> Option<Self> {
        match s {
            "red" => Some(ColorTag::Red),
            "yellow" => Some(ColorTag::Yellow),
            "green" => Some(ColorTag::Green),
            "blue" => Some(ColorTag::Blue),
            "purple" => Some(ColorTag::Purple),
            _ => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            ColorTag::Red => "红 · 废弃",
            ColorTag::Yellow => "黄 · 待定",
            ColorTag::Green => "绿 · 通过",
            ColorTag::Blue => "蓝 · 备选",
            ColorTag::Purple => "紫 · 精品",
        }
    }

    pub(crate) fn color(self) -> Color32 {
        match self {
            ColorTag::Red => Color32::from_rgb(239, 68, 68),
            ColorTag::Yellow => Color32::from_rgb(234, 179, 8),
            ColorTag::Green => Color32::from_rgb(34, 197, 94),
            ColorTag::Blue => Color32::from_rgb(59, 130, 246),
            ColorTag::Purple => Color32::from_rgb(168, 85, 247),
        }
    }
}

/// legacy filmstrip filter dropdown states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilmFilter {
    All,
    Unrated,
    Stars(u8),
    Untagged,
    Color(ColorTag),
}

impl FilmFilter {
    pub(crate) fn label(self) -> String {
        match self {
            FilmFilter::All => "全部图片".into(),
            FilmFilter::Unrated => "未评分".into(),
            FilmFilter::Stars(n) => format!("{n} 星"),
            FilmFilter::Untagged => "无色标".into(),
            FilmFilter::Color(tag) => tag.label().into(),
        }
    }

    pub(crate) fn matches(self, rating: u8, color_tag: Option<ColorTag>) -> bool {
        match self {
            FilmFilter::All => true,
            FilmFilter::Unrated => rating == 0,
            FilmFilter::Stars(n) => rating == n,
            FilmFilter::Untagged => color_tag.is_none(),
            FilmFilter::Color(tag) => color_tag == Some(tag),
        }
    }
}

/// Feature-independent face detection result stored on `Photo` for multi-face selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DetectedFace {
    pub anchors: Anchors,
    /// Normalized `[x, y, w, h]` in `0..1`.
    pub bbox: [f32; 4],
}

type DetectionKey = (PhotoId, u64, u64, Option<Anchors>);
type DetectionTask<T> = (DetectionKey, std::sync::mpsc::Receiver<Result<T, String>>);

/// Filmstrip sort order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FilmSort {
    #[default]
    ImportOrder,
    NameAsc,
    RatingDesc,
    EditedFirst,
}

impl FilmSort {
    pub(crate) fn label(self) -> &'static str {
        match self {
            FilmSort::ImportOrder => "默认顺序",
            FilmSort::NameAsc => "文件名 A-Z",
            FilmSort::RatingDesc => "评分高到低",
            FilmSort::EditedFirst => "已修图优先",
        }
    }
}

/// Filmstrip thumbnail card size tier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FilmThumbSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl FilmThumbSize {
    pub(crate) fn card_dims(self) -> (f32, f32) {
        match self {
            FilmThumbSize::Small => (72.0, 50.0),
            FilmThumbSize::Medium => (92.0, 64.0),
            FilmThumbSize::Large => (124.0, 86.0),
        }
    }

    pub(crate) fn short_label(self) -> &'static str {
        match self {
            FilmThumbSize::Small => "小",
            FilmThumbSize::Medium => "中",
            FilmThumbSize::Large => "大",
        }
    }
}

/// Ephemeral non-destructive hover preview for presets / LUTs / makeup tiles.
#[derive(Clone)]
pub(crate) struct HoverPreview {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) params: Params,
    pub(crate) cube: Option<Arc<CubeLut>>,
    pub(crate) hovered_since: std::time::Instant,
    pub(crate) committed_gen: Option<u64>,
}

/// One revertible parameter change chip produced by an AI Retouch turn.
#[derive(Clone, Debug)]
pub(crate) struct AiChangeChip {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) before: f32,
    pub(crate) after: f32,
    was_absent: bool,
}

impl AiChangeChip {
    pub(crate) fn can_revert(&self, params: &Params) -> bool {
        (effective_param(params, &self.key) - self.after).abs() <= 1e-4
    }
}

/// One recorded turn in the AI Retouch dialog history.
#[derive(Clone, Debug)]
pub(crate) struct AiHistoryEntry {
    pub photo_id: PhotoId,
    pub prompt: String,
    pub model: String,
    pub ref_name: String,
    pub result_line: String,
    pub ok: bool,
    pub changes: Vec<AiChangeChip>,
}

struct AiTarget {
    photo_id: PhotoId,
    recipe_gen: u64,
    source_rev: u64,
    crop_rev: u64,
    working_px: u32,
    prompt: String,
    model: String,
    ref_name: String,
    sync_reference: bool,
    preview_first: bool,
}

struct AiTask {
    target: AiTarget,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    receiver: std::sync::mpsc::Receiver<Result<lumacore::ai::guided::Outcome, String>>,
}

#[derive(Clone)]
struct FilterSlot{
    table:Option<Arc<CubeLut>>,
    source:Option<PathBuf>,
    label:String,
}
impl FilterSlot{
    fn capture(photo:&Photo)->Self{
        Self{table:photo.cube.clone(),source:photo.cube_path.clone(),label:photo.cube_name.clone()}
    }
    fn same(&self,photo:&Photo)->bool{
        self.source==photo.cube_path&&self.label==photo.cube_name&&match (&self.table,&photo.cube){
            (None,None)=>true,(Some(a),Some(b))=>Arc::ptr_eq(a,b),_=>false
        }
    }
    fn apply(&self,photo:&mut Photo){
        photo.cube.clone_from(&self.table);
        photo.cube_name.clone_from(&self.label);
        photo.cube_path.clone_from(&self.source);
    }
}

struct TrialView {
    zoom: f32,
    /// Previous image dimensions let pan follow the same point when the panel resizes.
    image_size: Option<Vec2>,
    face: Option<usize>,
    pan: Vec2,
    compare: bool,
    split: f32,
    sliding: bool,
}

impl Default for TrialView {
    fn default() -> Self {
        Self { zoom: 1., image_size: None, face: None, pan: Vec2::ZERO, compare: false, split: 0.5, sliding: false }
    }
}

pub(crate) struct AiPending {
    view: TrialView,
    target: AiTarget,
    pub(crate) plan: lumacore::ai::guided::Outcome,
    pub(crate) thumbs: Option<[egui::TextureHandle; 2]>,
    pub(crate) zoom_face:Option<usize>,
    /// Some(left_is_light) while the two recommendations are unlabeled.
    pub(crate) blind:Option<bool>,
    pub(crate) vote_saved:bool,
    pub(crate) loupe:egui::Pos2,
}

impl AiPending {
    pub(crate) fn shuffle()->bool {
        use std::hash::{BuildHasher,Hasher};
        std::collections::hash_map::RandomState::new().build_hasher().finish() & 1 != 0
    }
    pub(crate) fn belongs_to(&self, id: PhotoId) -> bool {self.target.photo_id==id}
}

/// Resolves `--panel` to a group number.
fn focus_group(panel: Option<&str>) -> Option<u8> {
    let text = panel?;
    match text.trim() {
        "图片图层" | "图层" => return Some(23),
        "局部调色" | "深度范围" | "点颜色" | "选区点修" | "选区消除" | "换景" | "场景特效" => return Some(lumacore::groups::LOCAL_ADJUSTMENTS),
        "祛雾" | "去雾" | "智能祛雾" => return Some(24),
        "光影" | "光影重塑" | "光影效果" | "光线复查" | "五官定向补光" | "人物与背景" | "参考光线" | "人物与背景分光" | "参考光线匹配" => return Some(20),
        "分人精修" | "生成式修复" | "手绘保护区" => return Some(10),
        "面部精修" => return Some(5),
        "背景虚化" | "镜头虚化" => return Some(4),
        _ => {}
    }
    if let Ok(n) = text.trim().parse::<u8>() {
        return Some(n);
    }
    crate::panel::GROUP_TITLES
        .iter()
        .find(|(_, title)| *title == text.trim())
        .map(|(g, _)| *g)
}

/// Returns true for Group 1–13 parameters stored sparsely in `Params::other`.
pub(crate) fn is_other_param(name: &str) -> bool {
    if lumacore::lighting::is_control(name) { return false; }
    !matches!(
        name,
        "cube_intensity"
            | "sewn_c" | "sewen_c" | "sediao_c" | "exposure_c" | "brightness_c" | "contrast_c"
            | "highlight_c" | "shadow_c" | "white_c" | "black_c" | "natural_saturation_c" | "saturation_c"
            | "sx_red" | "sx_orange" | "sx_yellow" | "sx_green" | "sx_light_green" | "sx_blue" | "sx_purple" | "sx_magenta"
            | "bhd_red" | "bhd_orange" | "bhd_yellow" | "bhd_green" | "bhd_light_green" | "bhd_blue" | "bhd_purple" | "bhd_magenta"
            | "md_red" | "md_orange" | "md_yellow" | "md_green" | "md_light_green" | "md_blue" | "md_purple" | "md_magenta"
            | "cg_blend" | "cg_balance"
            | "cg_shadows_h" | "cg_shadows_s" | "cg_shadows_l"
            | "cg_midtones_h" | "cg_midtones_s" | "cg_midtones_l"
            | "cg_highlights_h" | "cg_highlights_s" | "cg_highlights_l"
            | "cg_global_h" | "cg_global_s" | "cg_global_l"
            | "detail_texture" | "detail_moire"
            | "detail_sharp_amount" | "detail_sharp_radius" | "detail_sharp_detail" | "detail_sharp_mask"
            | "detail_noise_luminance" | "detail_noise_detail" | "detail_noise_contrast" | "detail_noise_color" | "detail_noise_smoothness"
            | "effects_grain_amount" | "effects_grain_size" | "effects_grain_roughness"
            | "cal_red_hue" | "cal_red_sat" | "cal_green_hue" | "cal_green_sat" | "cal_blue_hue" | "cal_blue_sat"
    )
}

/// Effective value for UI display, change detection, and preset matching:
/// preserves explicit `0.0` in `params.other` while falling back to `default_of(name)` when absent.
pub(crate) fn effective_param(params: &Params, name: &str) -> f32 {
    lumacore::spec::current(params,name)
}

pub(crate) fn matching_group_preset(params: &Params, group: u8) -> Option<&'static str> {
    crate::panel::presets_of(group)
        .iter()
        .find(|preset| {
            preset
                .values
                .iter()
                .all(|(name, expected)| (effective_param(params, name) - *expected).abs() <= 1e-4)
        })
        .map(|preset| preset.id)
}

fn usable(name: &str) -> bool {
    !(name.ends_with("_lut")
        || name.ends_with("_state")
        || name.ends_with("_filename")
        || name == "cube_preset_choice"
        || name == "lique_version")
}

#[allow(dead_code)]
fn get(params: &Params, name: &str) -> f32 {
    params.get_f32(name)
}

#[allow(dead_code)]
fn set(params: &mut Params, name: &str, value: f32) {
    params.set_f32(name, value);
}

pub(crate) fn set_param(params: &mut Params, name: &str, value: f32) {
    params.set_f32(name, value);
}

/// The four parametric curve sliders, read out of `curve_state`.
pub(crate) fn curve_sliders(params: &Params) -> [f32; 4] {
    let mut out = [0.0; 4];
    let Ok(v) = serde_json::from_str::<serde_json::Value>(params.curve_state.trim()) else {
        return out;
    };
    let Some(p) = v.get("parametric") else { return out };
    for (i, key) in ["shadows", "darks", "lights", "highlights"].iter().enumerate() {
        out[i] = p.get(*key).and_then(|x| x.as_f64()).map_or(0.0, |x| x as f32);
    }
    out
}

/// Writes the four parametric curve sliders back, keeping existing point lists intact.
pub(crate) fn set_curve_sliders(params: &mut Params, values: [f32; 4]) {
    let mut v: serde_json::Value = serde_json::from_str(params.curve_state.trim()).unwrap_or_else(|_| {
        serde_json::json!({
            "mode": "parametric",
            "channel": "rgb",
            "parametric": {},
            "points": {"rgb": [], "red": [], "green": [], "blue": []}
        })
    });
    let par = serde_json::json!({
        "shadows": values[0],
        "darks": values[1],
        "lights": values[2],
        "highlights": values[3],
    });
    if let Some(obj) = v.as_object_mut() {
        obj.insert("parametric".into(), par);
        obj.entry("mode").or_insert(serde_json::json!("parametric"));
    }
    let has_points = v
        .get("points")
        .and_then(|p| p.as_object())
        .map(|m| m.values().any(|arr| arr.as_array().map_or(false, |a| a.len() >= 2)))
        .unwrap_or(false);
    let all_zero = values.iter().all(|x| *x == 0.0);
    params.curve_state = if all_zero && !has_points { String::new() } else { v.to_string() };
}

#[allow(dead_code)]
fn tab_of_group(group: Option<u8>) -> usize {
    match group {
        Some(g) if g >= 14 => 1,
        _ => 0,
    }
}

/// How many numeric parameters of `group` differ from their defaults (respecting sparse defaults).
pub(crate) fn changed_in_group(params: &Params, group: u8, query: &str) -> usize {
    let Some((_, names)) = lumacore::groups::GROUPS.iter().find(|(g, _)| *g == group) else {
        return 0;
    };
    let q = query.trim().to_lowercase();
    names
        .iter()
        .filter(|n| usable(n))
        .filter(|n| {
            q.is_empty()
                || n.to_lowercase().contains(&q)
                || crate::panel::describe(n).0.to_lowercase().contains(&q)
        })
        .filter(|n| (effective_param(params, n) - crate::panel::default_of(n)).abs() > 1e-6)
        .count()
}

/// Resets only the parameters of `group` back to their defaults; returns how many moved.
pub(crate) fn reset_group(params: &mut Params, group: u8) -> usize {
    let Some((_, names)) = lumacore::groups::GROUPS.iter().find(|(g, _)| *g == group) else {
        return 0;
    };
    let mut moved = 0;
    for n in names.iter().filter(|n| usable(n)) {
        let d = crate::panel::default_of(n);
        if is_other_param(n) {
            if params.other.contains_key(*n) {
                let differed = (effective_param(params, n) - d).abs() > 1e-6;
                params.other.remove(*n);
                if differed {
                    moved += 1;
                }
            }
        } else if (params.get_f32(n) - d).abs() > 1e-6 {
            params.set_f32(n, d);
            moved += 1;
        }
    }
    if group == 20 && params.light_profile.take().is_some() { moved += 1; }
    if group == 16 && !params.curve_state.trim().is_empty() {
        params.curve_state.clear();
        params.curve_rgb_lut.clear();
        params.curve_red_lut.clear();
        params.curve_green_lut.clear();
        params.curve_blue_lut.clear();
        moved += 1;
    }
    if group == 18 && !params.cg_state.trim().is_empty() {
        params.cg_state.clear();
        moved += 1;
    }
    moved
}

/// Bounded GPU thumbnail pool: at most `THUMB_POOL_CAP` texture handles, LRU eviction.
pub const THUMB_POOL_CAP: usize = 64;

#[derive(Default)]
pub struct ThumbPool {
    display:crate::monitor::Profile,
    entries: Vec<(PhotoId, egui::TextureHandle)>,
}

impl ThumbPool {
    pub(crate) fn set_display(&mut self,display:crate::monitor::Profile){
        self.entries.clear();
        self.display=display;
    }
    pub fn new() -> ThumbPool {
        ThumbPool::default()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub fn contains(&self, id: PhotoId) -> bool {
        self.entries.iter().any(|(p, _)| *p == id)
    }

    pub fn get(&mut self, id: PhotoId) -> Option<egui::TextureHandle> {
        let idx = self.entries.iter().position(|(p, _)| *p == id)?;
        let entry = self.entries.remove(idx);
        let handle = entry.1.clone();
        self.entries.push(entry);
        Some(handle)
    }

    pub fn insert(&mut self, id: PhotoId, handle: egui::TextureHandle) {
        if let Some(idx) = self.entries.iter().position(|(p, _)| *p == id) {
            let _ = self.entries.remove(idx);
        }
        self.entries.push((id, handle));
        while self.entries.len() > THUMB_POOL_CAP {
            let _ = self.entries.remove(0);
        }
    }

    pub fn remove(&mut self, id: PhotoId) {
        self.entries.retain(|(p, _)| *p != id);
    }
}

fn effective_show_original(toggle: bool, space_down: bool, text_focused: bool) -> bool {
    toggle ^ (space_down && !text_focused)
}

fn apply_zoom_scroll(zoom: f32, scroll_delta_y: f32) -> f32 {
    if scroll_delta_y == 0.0 {
        zoom
    } else {
        (zoom * (1.0 + scroll_delta_y * 0.0015)).clamp(0.1, 12.0)
    }
}

pub fn zoom_about_cursor(zoom: f32, pan: Vec2, cursor: Vec2, _fit: f32, new_zoom: f32) -> (f32, Vec2) {
    let ratio = new_zoom / zoom.max(1e-6);
    let new_pan = pan * ratio + cursor * (1.0 - ratio);
    (new_zoom, new_pan)
}

pub fn split_uv(split: f32) -> (egui::Rect, egui::Rect) {
    let s = split.clamp(0.0, 1.0);
    (
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(s, 1.0)),
        egui::Rect::from_min_max(egui::pos2(s, 0.0), egui::pos2(1.0, 1.0)),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CropHandle {
    NW,
    NE,
    SW,
    SE,
    N,
    S,
    W,
    E,
    Move,
}

pub fn apply_crop_handle_drag(crop: Crop, handle: CropHandle, delta: [f32; 2]) -> Crop {
    const MIN: f32 = 0.02;
    let (mut x, mut y, mut w, mut h) = (crop.x, crop.y, crop.w, crop.h);
    match handle {
        CropHandle::Move => {
            x += delta[0];
            y += delta[1];
        }
        CropHandle::NW => {
            x += delta[0];
            y += delta[1];
            w -= delta[0];
            h -= delta[1];
        }
        CropHandle::NE => {
            y += delta[1];
            w += delta[0];
            h -= delta[1];
        }
        CropHandle::SW => {
            x += delta[0];
            w -= delta[0];
            h += delta[1];
        }
        CropHandle::SE => {
            w += delta[0];
            h += delta[1];
        }
        CropHandle::N => {
            y += delta[1];
            h -= delta[1];
        }
        CropHandle::S => h += delta[1],
        CropHandle::W => {
            x += delta[0];
            w -= delta[0];
        }
        CropHandle::E => w += delta[0],
    }
    w = w.clamp(MIN, 1.0);
    h = h.clamp(MIN, 1.0);
    x = x.clamp(0.0, 1.0 - w);
    y = y.clamp(0.0, 1.0 - h);
    Crop {
        x,
        y,
        w,
        h,
        ..crop
    }
}

pub fn hit_crop_handle(crect: egui::Rect, pos: egui::Pos2) -> Option<CropHandle> {
    const R: f32 = 12.0;
    let near = |a: egui::Pos2, b: egui::Pos2| (a.x - b.x).abs() <= R && (a.y - b.y).abs() <= R;
    let corners = [
        (egui::pos2(crect.left(), crect.top()), CropHandle::NW),
        (egui::pos2(crect.right(), crect.top()), CropHandle::NE),
        (egui::pos2(crect.left(), crect.bottom()), CropHandle::SW),
        (egui::pos2(crect.right(), crect.bottom()), CropHandle::SE),
        (egui::pos2(crect.center().x, crect.top()), CropHandle::N),
        (egui::pos2(crect.center().x, crect.bottom()), CropHandle::S),
        (egui::pos2(crect.left(), crect.center().y), CropHandle::W),
        (egui::pos2(crect.right(), crect.center().y), CropHandle::E),
    ];
    for (p, handle) in corners {
        if near(p, pos) {
            return Some(handle);
        }
    }
    if crect.contains(pos) {
        return Some(CropHandle::Move);
    }
    None
}

pub fn pixel_zoom_for(canvas: Vec2, img: (usize, usize), target_scale: f32) -> f32 {
    let fit = (canvas.x / img.0.max(1) as f32).min(canvas.y / img.1.max(1) as f32);
    if fit <= 0.0 {
        return 1.0;
    }
    (target_scale / fit).clamp(0.1, 12.0)
}

fn canvas_fit_rect(rect: egui::Rect, tex_size: (usize, usize), zoom: f32, pan: Vec2) -> egui::Rect {
    let tw = tex_size.0.max(1) as f32;
    let th = tex_size.1.max(1) as f32;
    let fit = (rect.width() / tw).min(rect.height() / th) * 0.96;
    let scale = (fit * zoom).max(0.02);
    let image_size = Vec2::new(tw * scale, th * scale);
    egui::Rect::from_center_size(rect.center() + pan, image_size)
}

fn action_button(
    ui: &mut egui::Ui, icon: Icon, label: &str, primary: bool, enabled: bool,
) -> egui::Response {
    let pal = theme::current(ui.ctx());
    let text = ui.painter().layout_no_wrap(
        label.to_string(), egui::FontId::proportional(12.0), pal.text_primary,
    );
    let size = Vec2::new(text.size().x + 42.0, theme::CONTROL_H);
    let button = egui::Button::new("").min_size(size).frame(false);
    let response = ui.add_enabled(enabled, button);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let hovered = response.hovered() || response.has_focus();
    let (bg, fg) = if !enabled {
        (if primary { pal.glass_card_bg } else { Color32::TRANSPARENT }, pal.text_disabled)
    } else if primary {
        (if hovered { pal.text_secondary } else { pal.text_primary }, pal.chrome_bg)
    } else if hovered {
        (pal.glass_card_hover, pal.text_primary)
    } else {
        (Color32::TRANSPARENT, pal.text_secondary)
    };
    let rect = response.rect;
    let p = ui.painter();
    p.rect_filled(rect, theme::RADIUS, bg);
    let start = rect.center() - Vec2::new((text.size().x + 22.0) * 0.5, 0.0);
    theme::draw_icon(p, start + Vec2::new(8.0, 0.0), 16.0, icon, fg);
    p.galley_with_override_text_color(start + Vec2::new(22.0, -text.size().y * 0.5), text, fg);
    response
}

pub(crate) struct Photo {
    pub(crate) id: PhotoId,
    pub(crate) path: PathBuf,
    pub(crate) source_dims: (usize, usize),
    pub(crate) thumbnail: Option<crate::preview::PreviewFrame>,
    pub(crate) is_raw: bool,
    pub(crate) capture: lumacore::capture::Capture,
    pub(crate) raw:lumacore::raw::Settings,
    pub(crate) developed:lumacore::raw::Settings,
    pub(crate) mem_source: Option<Arc<io::Source>>,
    pub(crate) base: Arc<ImageF>,
    pub(crate) params: Params,
    pub(crate) crop: Crop,
    pub(crate) cube: Option<Arc<CubeLut>>,
    pub(crate) cube_name: String,
    pub(crate) cube_path: Option<PathBuf>,
    pub(crate) liquify: Liquify,
    pub(crate) anchors: Option<Anchors>,
    pub(crate) texture: Option<egui::TextureHandle>,
    pub(crate) untouched: Option<egui::TextureHandle>,
    pub(crate) glass_backdrop: Option<egui::TextureHandle>,
    pub(crate) ambient: PhotoAmbient,
    pub(crate) histogram: Option<Histogram>,
    pub(crate) shown: (usize, usize),
    pub(crate) source_rev: u64,
    pub(crate) crop_rev: u64,
    pub(crate) recipe_gen: u64,
    pub(crate) rendered_spec: Option<RenderSpec>,
    pub(crate) untouched_source: Option<(u64, u64)>,
    pub(crate) submitted_spec: Option<RenderSpec>,
    pub(crate) last_error: Option<String>,
    pub(crate) reference: Option<Arc<ImageF>>,
    pub(crate) reference_name: String,
    pub(crate) history: crate::history::EditHistory,
    pub(crate) submitted_fast: bool,
    pub(crate) base_texture: Option<egui::TextureHandle>,
    base_texture_key: (u64, Crop),
    lens_focal: std::sync::OnceLock<Option<(u16, u16)>>,
    lens_match: std::sync::OnceLock<Option<lumacore::crop::lens_db::Setting>>,
    pub(crate) rating: u8,
    pub(crate) color_tag: Option<ColorTag>,
    pub(crate) framepick: Option<lumacore::framepick::FramepickPhotoMeta>,
    pub(crate) variant:u32,
    pub(crate) metadata:lumacore::xmp::Metadata,
    pub(crate) detected_faces: Vec<DetectedFace>,
    pub(crate) active_face_idx: Option<usize>,
    pub(crate) faces_probed: bool,
}

impl Photo {
    pub(crate) fn clear_color_reference(&mut self) {
        self.reference = None;
        self.reference_name.clear();
        self.params.color_profile = None;
        self.params.other.remove("color_match_strength");
    }

    pub(crate) fn params_for_save(&self) -> Params {
        let mut params = self.params.clone();
        if params.color_profile.is_none() {
            params.color_profile = self.reference.as_deref()
                .and_then(|img| lumacore::color_match::Profile::measure(img).ok());
        }
        params
    }

    pub(crate) fn lumix_profile(&self) -> Option<(u16, u16)> {
        if !self.is_raw { return None; }
        *self.lens_focal.get_or_init(|| lumacore::crop::lens_profile::detect_details(&self.path))
    }

    pub(crate) fn lens_match(&self) -> Option<lumacore::crop::lens_db::Setting> {
        *self.lens_match.get_or_init(|| lumacore::crop::lens_db::detect(&self.path))
    }

    fn lens_only(&self) -> Crop {
        Crop {
            lens: self.crop.lens, lumix_mm: self.crop.lumix_mm, lens_db: self.crop.lens_db,
            lumix_tca: self.crop.lumix_tca, lumix_aperture: self.crop.lumix_aperture,
            ..Crop::FULL
        }
    }

    pub(crate) fn with_crop_bounds(&self, bounds: Crop) -> Crop {
        Crop { geometry: self.crop.geometry, lens: self.crop.lens,
            lumix_mm: self.crop.lumix_mm, lumix_tca: self.crop.lumix_tca,
            lumix_aperture: self.crop.lumix_aperture, lens_db: self.crop.lens_db, ..bounds }
    }

    // An explicit GUI paste reuses the relative rectangle on this particular photo.
    // Bind it to the new aspect so batch export applies the same crop as the canvas.
    fn crop_for_source(&self, mut crop: Crop) -> Crop {
        crop.bind_lens(&self.path);
        let aspect = self.source_dims.0 as f32 / self.source_dims.1.max(1) as f32;
        if !crop.fits(aspect) {
            crop.source_aspect = aspect;
        }
        crop
    }

    pub(crate) fn shooting(&self)->lumacore::capture::Capture{
        self.capture.clone().with_fallback(self.framepick.as_ref().and_then(|m|m.exif.as_ref()))
    }

    pub(crate) fn from_loaded(id: PhotoId, loaded: crate::loader::LoadedPhoto) -> (Photo, Arc<io::Source>) {
        let crate::loader::LoadedPhoto { path, base, source_dims, thumbnail, is_raw, cached_source, framepick,catalog,catalog_lut,capture } = loaded;
        let mut photo = Photo::from_preview(id,path,is_raw,source_dims,Some(thumbnail),base);
        photo.capture=capture;
        photo.framepick=framepick;
        if let Some(doc)=catalog{
            photo.params=doc.params;photo.crop=doc.crop;photo.raw=doc.raw.for_source(photo.is_raw);
            photo.history.versions = doc.edit_versions;
            photo.variant=doc.variant;photo.rating=doc.rating.min(5);
            photo.color_tag=doc.color_tag.as_deref().and_then(ColorTag::from_key);
            photo.metadata=doc.metadata;
            photo.framepick=doc.framepick;
            photo.liquify=doc.liquify;
            photo.anchors=doc.anchors;
            photo.cube_name=doc.cube.as_deref().and_then(lumacore::cube::classic::from_path).map(|look|look.name.clone())
                .unwrap_or_else(||doc.cube.as_deref().and_then(Path::file_stem).unwrap_or_default().to_string_lossy().into_owned());
            photo.cube_path=doc.cube;
            photo.cube=catalog_lut;
        }
        (photo,cached_source)
    }

    fn from_preview(id:PhotoId,path:PathBuf,is_raw:bool,source_dims:(usize,usize),thumbnail:Option<crate::preview::PreviewFrame>,base:Arc<ImageF>)->Photo{
        Photo {
            id,
            path,
            source_dims,
            thumbnail,
            is_raw,
            raw:Default::default(),
            capture:Default::default(),
            developed:Default::default(),
            mem_source: None,
            base,
            params: Params::default(),
            crop: Crop::FULL,
            cube: None,
            cube_name: String::new(),
            cube_path: None,
            liquify: Liquify::default(),
            anchors: None,
            texture: None,
            untouched: None,
            glass_backdrop: None,
            ambient: PhotoAmbient::default(),
            histogram: None,
            shown: (0, 0),
            source_rev: 1,
            crop_rev: 1,
            recipe_gen: 1,
            rendered_spec: None,
            reference: None,
            reference_name: String::new(),
            history: crate::history::EditHistory::new(),
            submitted_fast: false,
            base_texture: None,
            base_texture_key: (0, Crop::FULL),
            lens_focal: Default::default(),
            lens_match: Default::default(),
            untouched_source: None,
            submitted_spec: None,
            last_error: None,
            rating: 0,
            color_tag: None,
            framepick:None,
            variant:0,
            metadata:Default::default(),
            detected_faces: Vec::new(),
            active_face_idx: None,
            faces_probed: false,
        }
    }

    fn open(id: PhotoId, path: &Path) -> Result<(Photo, Arc<io::Source>), String> {
        crate::loader::load_one(path).map(|loaded| Self::from_loaded(id, loaded))
    }

    pub(crate) fn snapshot(&self, label: &str) -> crate::history::EditSnapshot {
        crate::history::EditSnapshot {
            label: label.to_string(),
            raw:self.raw.clone(),
            metadata:self.metadata.clone(),
            curation:None,
            params: self.params.clone(),
            crop: self.crop,
            cube_name: self.cube_name.clone(),
            cube_path: self.cube_path.clone(),
            cube: self.cube.clone(),
            liquify: self.liquify.clone(),
            anchors: self.anchors,
            reference_name: self.reference_name.clone(),
            reference: self.reference.clone(),
        }
    }

    pub(crate) fn apply_snapshot(&mut self, snap: crate::history::EditSnapshot) {
        let crop_changed = snap.crop != self.crop;
        self.raw = snap.raw;
        self.metadata=snap.metadata;
        if let Some((rating,color_tag))=snap.curation{self.rating=rating;self.color_tag=color_tag;}
        self.params = snap.params;
        self.crop = snap.crop;
        self.cube_name = snap.cube_name;
        self.cube_path = snap.cube_path;
        self.cube = snap.cube;
        self.liquify = snap.liquify;
        self.reference_name = snap.reference_name;
        self.reference = snap.reference;
        if crop_changed {
            self.mark_crop_dirty();
        } else {
            self.mark_recipe_dirty();
        }
        self.anchors = snap.anchors;
        self.active_face_idx = self.detected_faces.iter().position(|f| Some(f.anchors) == self.anchors);
    }

    fn variant_suffix(&self)->String{
        if self.variant==0{String::new()}else{format!("-V{}",self.variant)}
    }

    pub(crate) fn is_edited(&self) -> bool {
        !self.raw.neutral() || self.params != Params::default()
            || self.crop != Crop::FULL
            || !self.cube_name.is_empty()
            || self.liquify != Liquify::default()
            || self.anchors.is_some()
            || self.reference.is_some()
    }

    pub(crate) fn current_spec(&self, working_px: u32) -> RenderSpec {
        RenderSpec {
            photo_id: self.id,
            source_rev: self.source_rev,
            crop_rev: self.crop_rev,
            recipe_gen: self.recipe_gen,
            working_px,
        }
    }

    pub(crate) fn mark_recipe_dirty(&mut self) {
        self.recipe_gen += 1;
        self.last_error = None;
    }

    pub(crate) fn detection_key(&self) -> DetectionKey {
        (self.id, self.source_rev, self.crop_rev, self.anchors)
    }

    pub(crate) fn mark_crop_dirty(&mut self) {
        for person in &mut self.liquify.faces { person.check_frame(self.crop); }
        // Detection boxes live in post-crop coordinates. Do not retain a
        // selected detection from the preceding frame after a geometry edit.
        if self.detected_faces.iter().any(|f| Some(f.anchors) == self.anchors) {
            self.anchors = None;
        }
        self.detected_faces.clear();
        self.active_face_idx = None;
        self.faces_probed = false;
        self.crop_rev += 1;
        self.recipe_gen += 1;
        self.last_error = None;
    }

    fn need_untouched(&self) -> bool {
        self.untouched.is_none() || self.untouched_source != Some((self.source_rev, self.crop_rev))
    }

    fn is_render_pending(&self, working_px: u32) -> bool {
        let spec = self.current_spec(working_px);
        self.rendered_spec != Some(spec) && self.last_error.is_none()
    }

    fn scale(&self, working_px: u32) -> f32 {
        let long = self.source_dims.0.max(self.source_dims.1) as f32;
        let work = long.min(working_px as f32).max(1.0);
        self.base.w.max(self.base.h) as f32 / work
    }

    pub(crate) fn build_preview_request(&self, working_px: u32) -> PreviewRequest {
        PreviewRequest {
            screen:None,
            working_space: self.developed.working_space,
            spec: self.current_spec(working_px),
            base: Arc::clone(&self.base),
            crop: self.crop,
            params: self.params.clone(),
            cube: self.cube.clone(),
            liquify: self.liquify.clone(),
            anchors: self.anchors,
            scale: self.scale(working_px),
            need_untouched: self.need_untouched(),
            reference: self.reference.clone(),
            interactive_max_edge: None,
        }
    }

    fn upload_tex(slot: &mut Option<egui::TextureHandle>, ctx: &egui::Context, name: String, image: egui::ColorImage) {
        match slot {
            Some(t) => t.set(image, egui::TextureOptions::LINEAR),
            None => *slot = Some(ctx.load_texture(name, image, egui::TextureOptions::LINEAR)),
        }
    }

    fn upload_preview(&mut self, ctx: &egui::Context, image: egui::ColorImage, size: (usize, usize)) {
        let (blurred, ambient) = glass::build_glass_backdrop(&image);
        self.ambient = ambient;
        Self::upload_tex(&mut self.glass_backdrop, ctx, format!("glass-bg-{}", self.id.0), blurred);
        Self::upload_tex(&mut self.texture, ctx, format!("preview-{}", self.id.0), image);
        self.shown = size;
    }

    fn upload_untouched(&mut self, ctx: &egui::Context, image: egui::ColorImage) {
        Self::upload_tex(&mut self.untouched, ctx, format!("untouched-{}", self.id.0), image);
    }
}

pub(crate) struct App {
    pub(crate) photos: Vec<Photo>,
    pub(crate) next_photo_id: u64,
    pub(crate) current: usize,
    pub(crate) zoom: f32,
    pub(crate) pan: Vec2,
    pub(crate) show_original: bool,
    pub(crate) compare_held: bool,
    pub(crate) working_px: u32,
    pub(crate) format: Format,
    pub(crate) quality: u8,
    pub(crate) tiff16: bool,
    pub(crate) psd16: bool,
    pub(crate) keep_exif: bool,
    pub(crate) color_space: lumacore::io::ColorSpace,
    pub(crate) long_edge: Option<u32>,
    pub(crate) super_resolution: bool,
    pub(crate) realplksr:bool,
    pub(crate) deblur: u8,
    pub(crate) ai_denoise: u8,
    pub(crate) portrait_protect:bool,
    pub(crate) noise_proof:crate::noise_proof::Review,
    pub(crate) mask_stats:crate::panels_ui::mask_stats::Meter,
    pub(crate) output_sharpen:lumacore::io::OutputSharpen,
    pub(crate) log: Arc<Mutex<Vec<String>>>,
    pub(crate) auto_export: Option<PathBuf>,
    pub(crate) auto_screenshot: Option<PathBuf>,
    pub(crate) screenshot_requested: bool,
    pub(crate) screenshot_wait_frames: u16,
    pub(crate) quit_after_export: bool,
    pub(crate) closing: bool,
    pub(crate) started: bool,
    pub(crate) status: String,
    pub(crate) live: Option<PathBuf>,
    pub(crate) preview: PreviewWorker,
    pub(crate) repaint_ctx: Arc<OnceLock<egui::Context>>,
    brand_icon: Option<egui::TextureHandle>,
    pub(crate) raw_ui:crate::raw_ui::Development,
    pub(crate) pro_ui: crate::pro_ui::Panel,
    pub(crate) monitor: crate::monitor::Monitor,
    pub(crate) lab:crate::lab::Workbench,
    pub(crate) sidecar:crate::sidecar::Panel,
    pub(crate) series:Option<crate::series::Review>,
    pub(crate) delivery:Option<crate::studio_batch::Desk>,
    pub(crate) delivery_undo:Vec<RenderSpec>,
    pub(crate) repair: crate::repair_ui::RepairTool,
    pub(crate) brush_mode: bool,
    pub(crate) brush_kind: BrushKind,
    pub(crate) brush_radius: f32,
    pub(crate) brush_strength: f32,
    pub(crate) brush_last_dab: Option<Pos2>,
    freeze_dabs: Vec<BrushStroke>,
    pub(crate) watermark: crate::watermark::Editor,
    pub(crate) batch_export: crate::export::BatchExport,
    pub(crate) anchor_mode: bool,
    pub(crate) anchor_points: Vec<[f32; 2]>,
    pub(crate) face_select_mode: bool,
    pub(crate) lens_focus_photo: Option<PhotoId>,
    pub(crate) moving_layer: Option<(PhotoId,usize)>,
    pub(crate) faces_task: Option<DetectionTask<Vec<DetectedFace>>>,
    pub(crate) light_review: Option<crate::panels_ui::light_review::Review>,
    pub(crate) light_tab: usize,
    pub(crate) light_task: Option<crate::panels_ui::portrait_light::MeterTask>,
    pub(crate) face_sync: Option<crate::face_sync::SyncReview>,
    pub(crate) psd_import: Option<std::sync::mpsc::Receiver<Result<PathBuf,String>>>,
    pub(crate) studio: crate::studio_ui::Studio,
    pub(crate) subscription: crate::subscription::Desk,
    pub(crate) focus_group: Option<u8>,
    pub(crate) focus_frames: u8,
    pub(crate) drag_from: Option<egui::Pos2>,
    pub(crate) ai_prompt: String,
    pub(crate) ai_prompt_focused: bool,
    pub(crate) rail_tab: RailTab,
    pub(crate) panel_tab: usize,
    pub(crate) show_preset_panel: bool,
    pub(crate) preset_drawer_tab: usize,
    pub(crate) show_ai_controls: bool,
    pub(crate) show_filmstrip: bool,
    reveal_current_thumb: bool,
    pub(crate) show_settings_window: bool,
    pub(crate) settings_tab: usize,
    pub(crate) show_task_center: bool,
    pub(crate) save_preset_dialog: Option<String>,
    pub(crate) user_presets: UserPresetStore,
    pub(crate) user_presets_path: Option<PathBuf>,
    pub(crate) facial_section: usize,
    pub(crate) facial_links: [bool; crate::panel::FACIAL_DUAL_COUNT],
    pub(crate) makeup_tab: usize,
    pub(crate) show_hidden_makeup: bool,
    pub(crate) hsl_tab: usize,
    pub(crate) idphoto_expanded: bool,
    pub(crate) histogram_channels: HistogramChannels,
    pub(crate) scopes:crate::scopes::Scopes,
    pub(crate) film_filter: FilmFilter,
    pub(crate) library:crate::library::Library,
    pub(crate) auto_sync:Option<(PhotoId,std::collections::BTreeSet<PhotoId>)>,
    pub(crate) sync_slider_draft:Option<(String,f32)>,
    pub(crate) film_sort: FilmSort,
    pub(crate) film_thumb_size: FilmThumbSize,
    pub(crate) culling: Option<crate::culling::Review>,
    pub(crate) theme_mode: ThemeMode,
    pub(crate) preset_covers: PresetCoverCache,
    pub(crate) preset_use_live_thumbs: bool,
    pub(crate) active_portrait_preset: Option<String>,
    pub(crate) gallery: crate::gallery::Gallery,
    pub(crate) last_photo_target: Option<Rect>,
    pub(crate) preset_thumbs_worker: PresetThumbWorker,
    pub(crate) preset_thumbs: HashMap<String, egui::TextureHandle>,
    pub(crate) preset_thumbs_pending: VecDeque<ThumbReady>,
    pub(crate) preset_thumbs_for: Option<PhotoId>,
    pub(crate) preset_thumbs_luts_for: Option<RenderSpec>,
    pub(crate) visible_lut_keys: Vec<String>,
    pub(crate) hover_preview: Option<HoverPreview>,
    pub(crate) hover_preview_seen_this_frame: bool,
    pub(crate) preview_override_seq: u64,
    pub(crate) ai_compare_held: bool,
    pub(crate) ai_compare_gen: u64,
    pub(crate) ai_dialog_rect: Option<Rect>,
    pub(crate) panel_query: String,
    pub(crate) panel_search_focused: bool,
    pub(crate) source_cache: crate::loader::SourceCache,
    pub(crate) loader: crate::loader::PhotoLoader,
    pub(crate) folder_watch: crate::watch::FolderWatch,
    pub(crate) loading: (usize, usize),
    pending_manifests: usize,
    focused_import: bool,
    pub(crate) exporter: crate::export::ExportWorker,
    pub(crate) closing_after_auto_export: bool,
    auto_export_result: Arc<OnceLock<Result<(), String>>>,
    auto_capture_result: Arc<OnceLock<Result<(), String>>>,
    pub(crate) export_hint_dismissed: bool,
    pub(crate) anchor_task: Option<DetectionTask<Anchors>>,
    pub(crate) face_task: Option<(PhotoId, std::sync::mpsc::Receiver<Option<bool>>)>,
    pub(crate) face_cache: std::collections::HashMap<PhotoId, Option<bool>>,
    pub(crate) thumb_pool: ThumbPool,
    pub(crate) selected: std::collections::BTreeSet<PhotoId>,
    pub(crate) clipboard: Option<(Params, Crop)>,
    copied_filter: Option<FilterSlot>,
    pub(crate) paste_with_crop: bool,
    pub(crate) export_marks: std::collections::HashMap<PhotoId, u8>,
    pub(crate) split_ab: bool,
    pub(crate) split_pos: f32,
    pub(crate) crop_overlay: bool,
    pub(crate) crop_before_edit: Option<Crop>,
    pub(crate) crop_custom_w: String,
    pub(crate) crop_custom_h: String,
    pub(crate) crop_px_w: String,
    pub(crate) crop_px_h: String,
    pub(crate) fast_preview: bool,
    pub(crate) last_edit_at: Option<std::time::Instant>,
    pub(crate) autosave_dirty_at: Option<std::time::Instant>,
    pub(crate) autosave_offer: Option<crate::autosave::Session>,
    restoring: VecDeque<crate::autosave::SessionPhoto>,
    pub(crate) dragging_split: bool,
    pub(crate) split_x_cache: f32,
    pub(crate) split_target_cache: Option<egui::Rect>,
    pub(crate) autosave_path: Option<PathBuf>,
    pub(crate) last_canvas_size: Option<Vec2>,
    pub(crate) crop_rect_cache: Option<egui::Rect>,
    pub(crate) crop_drag_handle: Option<CropHandle>,
    pub(crate) crop_drag_origin: Option<egui::Pos2>,
    pub(crate) ai_skill: String,
    pub(crate) ai_model: String,
    pub(crate) ai_models: Vec<String>,
    pub(crate) ai_custom_model: String,
    pub(crate) ai_models_task: Option<std::sync::mpsc::Receiver<Result<Vec<String>, String>>>,
    pub(crate) ai_ref_image: Option<Arc<ImageF>>,
    pub(crate) ai_ref_name: String,
    pub(crate) ai_ref_thumb: Option<egui::TextureHandle>,
    pub(crate) ai_ref_pending_thumb: Option<crate::preview::PreviewFrame>,
    pub(crate) ai_ref_sync_color_match: bool,
    pub(crate) ai_history: Vec<AiHistoryEntry>,
    pub(crate) catalog: lumacore::pack::Catalog,
    ai_undo: Option<(PhotoId, u64, crate::history::EditSnapshot)>,
    pub(crate) ai_review: bool,
    pub(crate) portrait_recipe:lumacore::ai::guided::portrait::Recipe,
    pub(crate) landscape_style:lumacore::ai::guided::landscape::Style,
    pub(crate) landscape_amount:u8,
    pub(crate) scenic_panel:bool,
    pub(crate) scenic_regions:bool,
    pub(crate) lut_brand: usize,
    pub(crate) lut_family:usize,
    pub(crate) lut_search:String,
    pub(crate) blind_portrait:bool,
    pub(crate) portrait_auto:bool,
    pub(crate) omitted_faces:Vec<[f32;4]>,
    pub(crate) looks: crate::look_desk::LookDesk,
    pub(crate) taste:lumacore::ai::guided::portrait::Preferences,
    taste_path:Option<PathBuf>,
    pub(crate) taste_enabled:bool,
    pub(crate) taste_undo:Option<lumacore::ai::guided::portrait::Preferences>,
    pub(crate) taste_notice:String,
    pub(crate) ai_preview_first: bool,
    pub(crate) ai_send_preview: bool,
    pub(crate) ai_json_only: bool,
    pub(crate) ai_pending: Option<AiPending>,
    pub(crate) layer_scope:Option<(PhotoId,u64,usize)>,
    ai_task: Option<AiTask>,
}

impl App {
    fn new(args: &GuiArgs, log: Arc<Mutex<Vec<String>>>) -> App {
        Self::new_with_paths(
            args,
            log,
            crate::autosave::default_path(),
            crate::user_presets::default_path(),
        )
    }

    fn new_with_paths(
        args: &GuiArgs,
        log: Arc<Mutex<Vec<String>>>,
        autosave_path: Option<PathBuf>,
        user_presets_path: Option<PathBuf>,
    ) -> App {
        let catalog = lumacore::pack::load();
        let repaint_ctx: Arc<OnceLock<egui::Context>> = Arc::new(OnceLock::new());
        let repaint_handle = Arc::clone(&repaint_ctx);
        let repaint_cb_handle = Arc::clone(&repaint_handle);
        let repaint_cb: crate::export::OnUpdate = Arc::new(move || {
            if let Some(ctx) = repaint_cb_handle.get() {
                ctx.request_repaint();
            }
        });
        let preview = PreviewWorker::new_engine(Some(Arc::new(move || {
            if let Some(ctx) = repaint_handle.get() {
                ctx.request_repaint();
            }
        })));
        let focus = focus_group(args.panel.as_deref());
        let rail_tab = RailTab::from_panel_arg(args.panel.as_deref(), focus);
        let open_ai_dialog = args
            .panel
            .as_deref()
            .map(|s| matches!(s.trim(), "AI" | "ai" | "AI修图" | "AI助手" | "风光" | "风光修图" | "本机风光" | "一键祛雾"))
            .unwrap_or(false);
        let ai_cfg = lumacore::ai::Config::load();
        let ai_models = lumacore::ai::list_configured_models(&ai_cfg);
        let ai_model = ai_models
            .first()
            .cloned()
            .unwrap_or_else(|| lumacore::ai::DEFAULT_MODEL.to_string());
        let (user_presets, preset_error) = match user_presets_path.as_deref()
            .map(UserPresetStore::load).transpose() {
            Ok(store) => (store.unwrap_or_default(), None),
            Err(e) => (UserPresetStore::default(), Some(e)),
        };

        let mut app = App {
            photos: Vec::new(),
            next_photo_id: 1,
            current: 0,
            zoom: 1.0,
            pan: Vec2::ZERO,
            show_original: false,
            compare_held: false,
            working_px: lumacore::project::DEFAULT_WORKING_PX,
            format: Format::Jpg,
            quality: 95,
            tiff16: false,
            psd16: false,
            keep_exif: true,
            color_space: lumacore::io::ColorSpace::Srgb,
            long_edge: None,
            super_resolution: false,
            realplksr:false,
            deblur: 0,
            ai_denoise: 0,
            noise_proof: Default::default(),
            mask_stats:Default::default(),
            portrait_protect:false,
                output_sharpen:Default::default(),
            log,
            auto_export: args.export.clone(),
            auto_screenshot: args.screenshot.clone(),
            screenshot_requested: false,
            screenshot_wait_frames: 0,
            quit_after_export: args.quit,
            closing: false,
            started: false,
            status: String::new(),
            live: None,
            preview,
            repaint_ctx,
            brand_icon: None,
            raw_ui:Default::default(),
            pro_ui:Default::default(),
            monitor:crate::monitor::Monitor::new(args.monitor_profile.as_deref()),
            lab:Default::default(),
            sidecar:Default::default(),
            series:None,
            delivery:None,delivery_undo:Vec::new(),
            repair: crate::repair_ui::RepairTool::new(rail_tab == RailTab::Repair),
            brush_mode: false,
            brush_kind: BrushKind::Push,
            brush_radius: 0.12,
            brush_strength: 0.7,
            brush_last_dab: None,
            freeze_dabs: Vec::new(),
            watermark: Default::default(),
            batch_export: Default::default(),
            anchor_mode: false,
            anchor_points: Vec::new(),
            face_select_mode: false,
            lens_focus_photo: None,
            moving_layer: None,
            faces_task: None,
            light_tab: match args.panel.as_deref() {
                Some("人物与背景" | "人物与背景分光")=>1,
                Some("参考光线" | "参考光线匹配")=>2,
                _=>0
            },
            light_task: None,
            light_review: None,
            face_sync: None,
            psd_import: None,
            studio: Default::default(),
            subscription: Default::default(),
            focus_group: focus,
            focus_frames: 6,
            drag_from: None,
            ai_prompt: String::new(),
            ai_prompt_focused: false,
            rail_tab,
            panel_tab: rail_tab.legacy_panel_tab(),
            show_preset_panel: true,
            preset_drawer_tab: 0,
            show_ai_controls: open_ai_dialog,
            show_filmstrip: true,
            reveal_current_thumb: false,
            show_settings_window: matches!(args.panel.as_deref(), Some("设置" | "水印" | "选片交付" | "监看文件夹")),
            settings_tab: match args.panel.as_deref() {
                Some("水印") => 1,
                Some("选片交付") => 2,
                Some("监看文件夹") => 3,
                _ => 0,
            },
            show_task_center: args.panel.as_deref() == Some("任务"),
            save_preset_dialog: None,
            user_presets,
            user_presets_path: user_presets_path.clone(),
            facial_section: 0,
            facial_links: [true; crate::panel::FACIAL_DUAL_COUNT],
            makeup_tab: 0,
            show_hidden_makeup: false,
            hsl_tab: 0,
            idphoto_expanded: false,
            histogram_channels: HistogramChannels::default(),
            scopes:Default::default(),
            film_filter: FilmFilter::All,
            library:Default::default(),
            auto_sync:None,
            sync_slider_draft:None,
            film_sort: FilmSort::ImportOrder,
            film_thumb_size: FilmThumbSize::Medium,
            culling: None,
            theme_mode: match args.theme.as_deref().map(|s| s.trim().to_ascii_lowercase()).as_deref() {
                Some("light" | "glacier" | "day" | "bright") => ThemeMode::GlacierLight,
                _ => ThemeMode::LuminousGlass,
            },
            preset_covers: PresetCoverCache::default(),
            preset_use_live_thumbs: false,
            active_portrait_preset: None,
            gallery: crate::gallery::Gallery::load(user_presets_path.as_deref()),
            last_photo_target: None,
            preset_thumbs_worker: PresetThumbWorker::new(Some(Arc::clone(&repaint_cb))),
            preset_thumbs: HashMap::new(),
            preset_thumbs_pending: VecDeque::new(),
            preset_thumbs_for: None,
            preset_thumbs_luts_for: None,
            visible_lut_keys: Vec::new(),
            hover_preview: None,
            hover_preview_seen_this_frame: false,
            preview_override_seq: 0,
            ai_compare_held: false,
            ai_compare_gen: 0,
            ai_dialog_rect: None,
            panel_query: match args.panel.as_deref(){
                Some("手绘保护区")=>"手绘保护区".into(),
                Some("祛雾"|"去雾"|"智能祛雾")=>"智能祛雾".into(),
                _=>String::new(),
            },
            panel_search_focused: false,
            source_cache: crate::loader::SourceCache::new(),
            loader: crate::loader::PhotoLoader::with_update(Some(Arc::clone(&repaint_cb))),
            loading: (0, 0),
            pending_manifests: 0,
            focused_import: false,
            folder_watch: crate::watch::FolderWatch::default(),
            exporter: crate::export::ExportWorker::with_update(Some(Arc::clone(&repaint_cb))),
            closing_after_auto_export: false,
            auto_export_result: Arc::default(),
            auto_capture_result: Arc::default(),
            export_hint_dismissed: false,
            anchor_task: None,
            face_task: None,
            face_cache: std::collections::HashMap::new(),
            thumb_pool: ThumbPool::new(),
            selected: std::collections::BTreeSet::new(),
            clipboard: None,
            copied_filter:None,
            paste_with_crop: false,
            export_marks: std::collections::HashMap::new(),
            split_ab: false,
            split_pos: 0.5,
            crop_overlay: rail_tab == RailTab::Crop,
            crop_before_edit: None,
            crop_custom_w: "4".into(),
            crop_custom_h: "5".into(),
            crop_px_w: "1080".into(),
            crop_px_h: "1440".into(),
            fast_preview: false,
            last_edit_at: None,
            autosave_dirty_at: None,
            autosave_offer: None,
            restoring: VecDeque::new(),
            dragging_split: false,
            split_x_cache: 0.0,
            split_target_cache: None,
            autosave_path,
            last_canvas_size: None,
            crop_rect_cache: None,
            crop_drag_handle: None,
            crop_drag_origin: None,
            ai_skill: catalog
                .skill(&ai_cfg.skill)
                .or_else(|| catalog.skill(lumacore::ai::DEFAULT_SKILL))
                .map(|s| s.id.clone())
                .unwrap_or_else(|| lumacore::ai::DEFAULT_SKILL.to_string()),
            ai_model,
            ai_models,
            ai_custom_model: String::new(),
            ai_models_task: None,
            ai_ref_image: None,
            ai_ref_name: String::new(),
            ai_ref_thumb: None,
            ai_ref_pending_thumb: None,
            ai_ref_sync_color_match: true,
            ai_history: Vec::new(),
            catalog,
            ai_undo: None,
            ai_review: false,
            portrait_recipe:Default::default(),
            blind_portrait:args.panel.as_deref()==Some("人像盲选"),
            looks: Default::default(),
            portrait_auto:true,omitted_faces:Vec::new(),taste:Default::default(),taste_enabled:true,
            landscape_style:lumacore::ai::guided::landscape::Style::Auto, landscape_amount:65,
            scenic_panel:matches!(args.panel.as_deref(),Some("风光"|"风光修图"|"本机风光"|"一键祛雾")),
            scenic_regions:true,
            lut_brand: match args.panel.as_deref().map(str::trim) {
                Some("富士胶片") => 1, Some("柯达胶片") => 2, _ => 0,
            },
            lut_family: if args.panel.as_deref().map(str::trim)==Some("电影胶片") { 5 } else { 0 },
            lut_search:String::new(),
            taste_path:if cfg!(test){None}else{crate::runtime::taste_file()},taste_undo:None,taste_notice:String::new(),
            ai_preview_first: true,
            ai_send_preview: ai_cfg.with_image,
            ai_json_only: false,
            ai_pending: None,
            layer_scope:None,
            ai_task: None,
        };
        app.raw_ui.expand=args.panel.as_deref()==Some("RAW");
        app.pro_ui.expand=matches!(args.panel.as_deref(),Some("专业显影" | "相机标定" | "屏幕校色" | "双光源"));
        app.scopes.set_panel(args.panel.as_deref());
        app.lab.from_panel(args.panel.as_deref());
        if let Some(e) = preset_error {
            app.note(format!("个人预设读取失败，已保留原文件。{e}"));
        }
        if !app.catalog.problems.is_empty() || !app.catalog.conflicts.is_empty() {
            app.note(format!(
                "扩展包：{} 条问题（运行 `LumaIsle packs` 看详情）",
                app.catalog.problems.len() + app.catalog.conflicts.len()
            ));
        }
        if !args.quit && args.export.is_none() && args.screenshot.is_none() {
            if let Some(path) = app.autosave_path.clone() {
                if let Ok(Some(session)) = crate::autosave::load(&path) {
                    if !session.photos.is_empty() {
                        app.autosave_offer = Some(session);
                    }
                }
            }
        }
        if let Some(path) = &args.open {
            let id = app.alloc_photo_id();
            match Photo::open(id, path) {
                Ok((mut photo, source)) => {
                    app.note(format!("已打开 {}", path.display()));
                    if args.params.is_none(){
                        if let Err(e)=app.raw_ui.configure(&mut photo){app.note(e);}
                    }
                    app.source_cache.insert(path.to_path_buf(), source);
                    app.photos.push(photo);
                }
                Err(reason) => app.note(format!("打开失败：{reason}")),
            }
        }
        if let Some(path) = &args.params {
            // An explicit --open selects the target, even if the recipe names another photo.
            if let Err(reason) = app.apply_project_file(path, args.open.is_some(), false) {
                app.note(format!("参数载入失败：{reason}"));
                app.auto_export = None;
            }
        }
        if let Some(path) = &args.import_manifest {
            app.enqueue_manifest(path);
        }
        if app.crop_overlay {
            app.crop_before_edit = app.photo().map(|p| p.crop);
        }
        if args.panel.as_deref()==Some("光线复查"){app.start_light_review();}
        if args.panel.as_deref()==Some("组照交付"){app.open_delivery(app.current,true);}
        if args.panel.as_deref() == Some("智能消除") { app.repair.enable_inpaint(); }
        if let Some(panel @ ("订阅修图"|"ChatGPT"|"Gemini"|"Gemini App"|"Antigravity"|"生成队列"|"同人换装"|"参考库"))=args.panel.as_deref() {
            app.subscription.open_panel(panel);
        }
        if let Some(kind)=crate::subscription::Portrait::from_panel(args.panel.as_deref()) {
            app.portrait_edit(kind,None);
        }
        if let Some(path)=app.taste_path.as_deref(){
            match lumacore::ai::guided::portrait::Preferences::load(path){
                Ok(taste)=>app.taste=taste,
                Err(_)=>app.taste_notice="无法读取偏好文件，暂时只使用本机测量。".into(),
            }
        }
        if let Some(path)=&args.review_plan {app.start_offline_trial(path.clone());}
        if matches!(args.panel.as_deref(),Some("本机人像"|"人像盲选")){app.local_trial(None);}
        if app.scenic_panel{
            app.ai_skill="landscape".into();
            if args.panel.as_deref()==Some("本机风光"){app.landscape_trial(app.landscape_style);}
            if args.panel.as_deref()==Some("一键祛雾"){app.dehaze_trial();}
        }
        if let Some(dir)=&args.edit_task { app.subscription.restore(dir); }
        if let Some(dir)=&args.queue_dir { app.subscription.restore_queue(dir); }
        if args.panel.as_deref() == Some("点选路人") { app.repair.enable_pedestrian(); }
        if args.panel.as_deref() == Some("光影画笔") { app.repair.enable_tone(lumacore::repair::Mode::Dodge); }
        if focus == Some(10) && app.photo().is_some_and(|p| p.liquify.faces.is_empty()) {
            app.start_faces_detect();
        }
        if matches!(args.panel.as_deref(), Some("挑片" | "辅助挑片")) && !app.photos.is_empty() {
            app.culling = Some(crate::culling::Review::new(&app.photos, &app.visible_indices()));
        }
        app.log_line(format!("panel={:?} focus={:?} tab={:?}", args.panel, app.focus_group, app.rail_tab));
        app
    }

    pub(crate) fn set_theme_mode(&mut self, ctx: &egui::Context, next: ThemeMode) {
        if self.theme_mode == next {
            return;
        }
        self.theme_mode = next;
        theme::apply_theme(ctx, next);
        self.status = format!("已切换外观：{}", next.label());
    }

    pub(crate) fn set_rail_tab(&mut self, next: RailTab) {
        if self.rail_tab == next {
            return;
        }
        self.lens_focus_photo=None;
        self.moving_layer=None;
        let was_crop = self.rail_tab == RailTab::Crop;
        if self.rail_tab == RailTab::Looks { self.looks.clear(); }
        if next == RailTab::Looks && self.ai_pending.is_none() { self.show_ai_controls=false; self.clear_hover_preview(); }
        self.repair.reset_sample();
        self.repair.active = next == RailTab::Repair;
        if self.repair.active {
            self.activate_repair();
        }
        self.rail_tab = next;
        self.panel_tab = next.legacy_panel_tab();
        self.panel_query.clear();
        self.panel_search_focused = false;
        if next == RailTab::Crop {
            self.crop_before_edit = self.photo().map(|p| p.crop);
            self.crop_overlay = true;
            self.brush_mode = false;
            self.face_select_mode = false;
            self.anchor_mode = false;
        } else if was_crop {
            self.crop_overlay = false;
            self.crop_before_edit = None;
        }
    }

    fn alloc_photo_id(&mut self) -> PhotoId {
        let id = PhotoId(self.next_photo_id);
        self.next_photo_id += 1;
        id
    }

    fn attach_repaint_context(&self, ctx: egui::Context) {
        let _ = self.repaint_ctx.set(ctx);
    }

    fn on_active_photo_changed(&mut self, previous_index: Option<usize>) {
        self.pro_ui.switch_photo();
        self.moving_layer=None;
        self.repair.reset_sample();
        if let Some(prev) = previous_index {
            if let Some(photo) = self.photos.get_mut(prev) {
                photo.submitted_spec = None;
            }
        }
        let active_id = if let Some(photo) = self.photos.get_mut(self.current) {
            photo.submitted_spec = None;
            Some(photo.id)
        } else {
            None
        };
        self.hover_preview = None;
        self.ai_compare_held = false;
        self.brush_last_dab = None;
        self.freeze_dabs.clear();
        self.last_edit_at = None;
        self.drag_from = None;
        self.dragging_split = false;
        self.face_select_mode = false;
        self.anchor_mode = false;
        self.anchor_points.clear();
        self.crop_drag_handle = None;
        self.crop_drag_origin = None;
        self.crop_rect_cache = None;
        self.crop_before_edit = self.photo().filter(|_| self.crop_overlay).map(|p| p.crop);
        self.preset_thumbs_worker.cancel();
        self.preset_thumbs.clear();
        self.preset_thumbs_pending.clear();
        self.preset_thumbs_for = None;
        self.preset_thumbs_luts_for = None;
        self.preview.invalidate_for_photo(active_id);
    }

    pub(crate) fn note_hover_preview(
        &mut self,
        key: String,
        label: String,
        params: Params,
        cube: Option<Arc<CubeLut>>,
    ) {
        if self.brush_mode || self.crop_overlay || self.photo().is_none() {
            return;
        }
        self.hover_preview_seen_this_frame = true;
        if let Some(existing) = &self.hover_preview {
            if existing.key == key {
                return;
            }
        }
        self.hover_preview = Some(HoverPreview {
            key,
            label,
            params,
            cube,
            hovered_since: std::time::Instant::now(),
            committed_gen: None,
        });
    }

    pub(crate) fn clear_hover_preview(&mut self) {
        self.hover_preview = None;
        self.hover_preview_seen_this_frame = false;
    }

    fn update_hover_preview_timer(&mut self, ctx: &egui::Context) {
        if !self.hover_preview_seen_this_frame && self.hover_preview.is_some() {
            self.hover_preview = None;
            return;
        }
        if let Some(hp) = &mut self.hover_preview {
            if hp.committed_gen.is_none() {
                if hp.hovered_since.elapsed() >= Duration::from_millis(85) {
                    self.preview_override_seq = self.preview_override_seq.wrapping_add(1).max(1);
                    hp.committed_gen = Some(u64::MAX - self.preview_override_seq);
                } else {
                    ctx.request_repaint_after(Duration::from_millis(90));
                }
            }
        }
    }

    /// Returns `(synthetic_recipe_gen, override_params, override_cube, banner_label)` when
    /// either hold-to-compare AI Before or a debounced preset/LUT hover preview is active.
    pub(crate) fn active_preview_override(&self) -> Option<(u64, &Params, Option<Arc<CubeLut>>, String)> {
        let photo = self.photos.get(self.current)?;
        if self.ai_compare_held {
            if let Some((uid, _, undo_params)) = &self.ai_undo {
                if *uid == photo.id && self.ai_compare_gen != 0 {
                    return Some((
                        self.ai_compare_gen,
                        &undo_params.params,
                        undo_params.cube.clone(),
                        "对比 AI 修图前（松开恢复）".to_string(),
                    ));
                }
            }
        }
        if self.rail_tab==RailTab::Looks && self.ai_pending.is_none() {
            if let Some((id,params,name))=self.looks.preview(photo.current_spec(self.working_px)) {
                return Some((id,params,photo.cube.clone(),format!("智能候选 · {name} · 尚未应用")));
            }
        }
        if let Some(hp) = &self.hover_preview {
            if let Some(gen) = hp.committed_gen {
                let cube = if hp.key=="lut_hover:original"{None}else{hp.cube.clone().or_else(|| photo.cube.clone())};
                if hp.key.starts_with("show-local-mask-") {
                    return Some((gen,&hp.params,cube,hp.label.clone()));
                }
                return Some((gen, &hp.params, cube, format!("预览：{}（点击应用）", hp.label)));
            }
        }
        None
    }

    fn expected_render_spec(&self, photo: &Photo) -> RenderSpec {
        let mut spec = photo.current_spec(self.working_px);
        if let Some((gen, _, _, _)) = self.active_preview_override() {
            spec.recipe_gen = gen;
        }
        spec
    }

    fn preset_thumbs_poll(&mut self, ctx: &egui::Context) {
        let active_id = self.photo().map(|p| p.id);
        for ready in self.preset_thumbs_worker.drain() {
            if Some(ready.photo_id) == active_id {
                self.preset_thumbs_pending.push_back(ready);
            }
        }
        // Bound per-frame texture uploads for both film and preset thumbnails.
        for _ in 0..4 {
            let Some(ready) = self.preset_thumbs_pending.pop_front() else { break };
            if Some(ready.photo_id) != active_id || !self.preset_thumbs_worker.current(&ready) {
                continue;
            }
            let handle = ctx.load_texture(
                format!("pthumb-{}-{}", ready.photo_id.0, ready.key),
                ready.frame.into_color_image(),
                egui::TextureOptions::LINEAR,
            );
            self.preset_thumbs.insert(ready.key, handle);
        }
        if !self.preset_thumbs_pending.is_empty() {
            ctx.request_repaint();
        }
    }

    fn preset_thumbs_schedule(&mut self) {
        if self.closing || self.closing_after_auto_export || self.photo().is_some_and(Photo::raw_pending)
            || (self.show_ai_controls && self.ai_pending.is_some()) {
            return;
        }
        let Some(photo) = self.photos.get(self.current) else { return };
        // Wait until the active photo has finished its first canvas frame so startup stays snappy
        if photo.texture.is_none() {
            return;
        }
        let photo_id = photo.id;
        let working_space = photo.developed.working_space;
        let base = Arc::clone(&photo.base);

        if self.rail_tab == RailTab::Portrait
            && self.show_preset_panel
            && self.preset_thumbs_for != Some(photo_id)
        {
            let mut items = Vec::with_capacity(self.catalog.presets.len() + self.user_presets.presets.len() + 1);
            items.push(ThumbItem::Original { key: "preset:original".into() });
            for preset in &self.catalog.presets {
                let mut params = Params::default();
                if !self.preset_use_live_thumbs && preset.id.starts_with("study-") {continue;}
                if params.apply_preset_amount(preset,self.gallery.amount as f32).is_ok() {
                    items.push(ThumbItem::Preset {
                        key: format!("preset:{}", preset.id),
                        params,
                    });
                }
            }
            for user in self.user_presets.presets.iter().filter(|_|self.preset_drawer_tab==1) {
                items.push(ThumbItem::Preset {
                    key: format!("user:{}", user.id),
                    params: user.params.clone(),
                });
            }
            self.preset_thumbs_worker.submit(ThumbBatchRequest { screen:self.monitor.profile.clone(), photo_id, working_space, base, edit: None, items });
            self.preset_thumbs_for = Some(photo_id);
            self.preset_thumbs_luts_for = None;
        } else if self.rail_tab == RailTab::Filters {
            let spec = photo.current_spec(self.working_px);
            if self.preset_thumbs_luts_for == Some(spec) { return; }
            if self.last_edit_at.is_some_and(|t| t.elapsed() < PREVIEW_SETTLE) { return; }
            let edit = Some(photo.build_preview_request(self.working_px));
            self.preset_thumbs_pending.clear();
            self.preset_thumbs.retain(|key, _| !key.starts_with("lut:"));
            let mut items = Vec::with_capacity(self.catalog.luts.len() + 1);
            items.push(ThumbItem::Original { key: "lut:original".into() });
            for lut in &self.catalog.luts {
                items.push(ThumbItem::Lut {
                    key: format!("lut:{}:{}", lut.pack,lut.id),
                    path: lut.path.clone(),
                    intensity: lut.intensity,
                });
            }
            // Render the current viewport first, then fill the off-screen catalogue.
            items.sort_by_key(|item| match item {
                ThumbItem::Original { .. } => 0,
                ThumbItem::Lut { key, .. } => self.visible_lut_keys.iter().position(|k| k == key)
                    .map_or(usize::MAX, |n| n + 1),
                _ => usize::MAX,
            });
            self.preset_thumbs_worker.submit(ThumbBatchRequest { screen:self.monitor.profile.clone(), photo_id, working_space, base, edit, items });
            self.preset_thumbs_luts_for = Some(spec);
            self.preset_thumbs_for = None;
        }
    }

    fn retry_preview(&mut self) {
        if let Some(photo) = self.photos.get_mut(self.current) {
            photo.last_error = None;
            photo.submitted_spec = None;
        }
    }

    fn preview_poll(&mut self, ctx: &egui::Context) {
        let Some(outcome) = self.preview.poll() else { return };
        let expected_spec = match self.photos.get(self.current) {
            Some(photo) => self.expected_render_spec(photo),
            None => return,
        };
        let Some(photo) = self.photos.get_mut(self.current) else { return };
        if photo.id != outcome.key.photo_id() || expected_spec != outcome.key.spec {
            return;
        }
        match outcome.result {
            Ok(output) => {
                let rendered_size = (output.rendered.width, output.rendered.height);
                let rendered_img = output.rendered.into_color_image();
                match output.untouched {
                    UntouchedUpdate::Unchanged => {}
                    UntouchedUpdate::SameAsRendered => {
                        let copy = rendered_img.clone();
                        photo.upload_untouched(ctx, copy);
                        photo.untouched_source = Some((photo.source_rev, photo.crop_rev));
                    }
                    UntouchedUpdate::Frame(frame) => {
                        photo.upload_untouched(ctx, frame.into_color_image());
                        photo.untouched_source = Some((photo.source_rev, photo.crop_rev));
                    }
                }
                let analysis=output.analysis.map(|p|p.into_color_image());
                let reference=analysis.as_ref().unwrap_or(&rendered_img);
                self.scopes.ingest(ctx,expected_spec,reference);
                photo.histogram=Some(Histogram::from_color_image(reference));
                photo.upload_preview(ctx, rendered_img, rendered_size);
                photo.rendered_spec = Some(expected_spec);
                photo.last_error = None;
            }
            Err(reason) => {
                photo.last_error = Some(reason.clone());
                self.note(format!("预览失败：{reason}"));
            }
        }
    }

    fn preview_schedule(&mut self) {
        if self.closing || self.closing_after_auto_export || self.photo().is_some_and(Photo::raw_pending) {
            return;
        }
        let working_px = self.working_px;
        if !self.fast_preview || self.last_edit_at.is_some_and(|t| t.elapsed() >= PREVIEW_SETTLE) {
            self.last_edit_at = None;
        }
        let dragging = self.last_edit_at.is_some();
        let override_data = self
            .active_preview_override()
            .map(|(gen, params, cube, _)| (gen, params.clone(), cube));
        let request = match self.photos.get(self.current) {
            Some(photo) => {
                let mut spec = photo.current_spec(working_px);
                if let Some((gen, _, _)) = &override_data {
                    spec.recipe_gen = *gen;
                }
                let needs = photo.rendered_spec != Some(spec)
                    && photo.submitted_spec != Some(spec)
                    && photo.last_error.is_none();
                if needs || (photo.submitted_fast && !dragging) {
                    let mut req = photo.build_preview_request(working_px);
                    req.spec = spec;
                    req.screen = self.monitor.profile.clone();
                    if let Some((_, ref params, ref cube)) = override_data {
                        req.params = params.clone();
                        req.cube = cube.clone();
                        if self.ai_compare_held {
                            if let Some((id,_,before)) = &self.ai_undo {
                                if *id==photo.id {
                                    req.reference=before.reference.clone();
                                    req.liquify=before.liquify.clone();
                                }
                            }
                        }
                    }
                    if self.fast_preview && dragging && override_data.is_none() {
                        req.interactive_max_edge = Some(560);
                    }
                    Some(req)
                } else {
                    None
                }
            }
            None => None,
        };
        let Some(request) = request else { return };
        let spec = request.spec;
        let was_fast = request.interactive_max_edge.is_some();
        match self.preview.submit(request) {
            Ok(_) => {
                if let Some(photo) = self.photos.get_mut(self.current) {
                    photo.submitted_spec = Some(spec);
                    photo.submitted_fast = was_fast;
                }
            }
            Err(reason) => {
                if let Some(photo) = self.photos.get_mut(self.current) {
                    photo.submitted_spec = Some(spec);
                    photo.last_error = Some(reason.clone());
                }
                self.note(format!("预览失败：{reason}"));
            }
        }
    }

    pub(crate) fn note(&mut self, line: String) {
        self.status = line.clone();
        self.log_line(line);
    }

    fn log_line(&mut self, line: String) {
        if let Some(path) = &self.live {
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                use std::io::Write as _;
                let _ = writeln!(file, "{line}");
            }
        }
        if let Ok(mut lines) = self.log.lock() {
            lines.push(line);
        }
    }

    pub(crate) fn photo(&self) -> Option<&Photo> {
        self.photos.get(self.current)
    }

    pub(crate) fn photo_mut(&mut self) -> Option<&mut Photo> {
        self.photos.get_mut(self.current)
    }

    // -----------------------------------------------------------------------
    // Filmstrip filtering, ratings, color tags, selection, and sync
    // -----------------------------------------------------------------------

    fn film_visible(&self,p:&Photo)->bool{
        self.film_filter.matches(p.rating,p.color_tag)&&self.library.active.accepts(p)
    }
    pub(crate) fn visible_indices(&self) -> Vec<usize> {
        let mut out: Vec<usize> = self
            .photos
            .iter()
            .enumerate()
            .filter(|(_, p)| self.film_visible(p))
            .map(|(i, _)| i)
            .collect();
        match self.film_sort {
            FilmSort::ImportOrder => {}
            FilmSort::NameAsc => {
                out.sort_by_cached_key(|&idx| {
                    self.photos[idx].path.file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default()
                });
            }
            FilmSort::RatingDesc => {
                out.sort_by(|&a, &b| {
                    self.photos[b]
                        .rating
                        .cmp(&self.photos[a].rating)
                        .then_with(|| a.cmp(&b))
                });
            }
            FilmSort::EditedFirst => {
                out.sort_by_cached_key(|&idx| !self.photos[idx].is_edited());
            }
        }
        out
    }

    pub(crate) fn hidden_selected_count(&self) -> usize {
        self.photos
            .iter()
            .filter(|p| self.selected.contains(&p.id) && !self.film_visible(p))
            .count()
    }

    pub(crate) fn set_film_filter(&mut self, next: FilmFilter) {
        self.film_filter = next;
        self.reconcile_current_with_filter();
    }

    pub(crate) fn select_all_visible(&mut self) {
        let vis = self.visible_indices();
        for idx in vis {
            self.selected.insert(self.photos[idx].id);
        }
    }

    pub(crate) fn toggle_photo_rating(&mut self, index: usize, star: u8) {
        let next_rating = if let Some(p) = self.photos.get_mut(index) {
            let target = star.min(5);
            p.rating = if p.rating == target { 0 } else { target };
            Some(p.rating)
        } else {
            None
        };
        if let Some(r) = next_rating {
            self.mark_autosave_dirty();
            self.status = if r == 0 {
                "已清除评分".into()
            } else {
                format!("已评为 {r} 星")
            };
        }
        self.reconcile_current_with_filter();
    }

    pub(crate) fn toggle_photo_color_tag(&mut self, index: usize, tag: ColorTag) {
        let updated = if let Some(p) = self.photos.get_mut(index) {
            p.color_tag = if p.color_tag == Some(tag) { None } else { Some(tag) };
            Some(p.color_tag)
        } else {
            None
        };
        if let Some(next_tag) = updated {
            self.mark_autosave_dirty();
            self.status = match next_tag {
                Some(t) => format!("已标记色标：{}", t.label()),
                None => "已清除色标".into(),
            };
        }
        self.reconcile_current_with_filter();
    }

    pub(crate) fn reconcile_current_with_filter(&mut self) {
        if self.photos.is_empty() || self.photo().is_some_and(|p| self.film_visible(p)) {
            return;
        }
        let next = self.visible_indices().first().copied().unwrap_or(NO_CURRENT_PHOTO);
        if next != self.current {
            let prev = (self.current < self.photos.len()).then_some(self.current);
            self.switch_to(next, prev);
        }
    }

    pub(crate) fn set_sync_follow(&mut self,on:bool){
        self.sync_slider_draft=None;
        self.auto_sync=if on&&self.hidden_selected_count()==0{
            self.photo().filter(|p|self.selected.iter().any(|s|*s!=p.id))
                .map(|p|(p.id,self.selected.clone()))
        }else{None};
    }
    pub(crate) fn check_sync_follow(&mut self){
        if self.auto_sync.as_ref().is_some_and(|(src,set)|self.photo().is_none_or(|p|p.id!=*src)
            ||&self.selected!=set||self.hidden_selected_count()!=0){
            self.set_sync_follow(false);
        }
    }
    pub(crate) fn finish_sync_slider(&mut self,key:&str,label:&str,value:f32){
        self.check_sync_follow();
        let Some((src,ids))=&self.auto_sync else{return};
        if !matches!(lumacore::groups::group_of(key),Some(15|17|19|20|21)){return;}
        let mut total=0;
        for p in self.photos.iter_mut().filter(|p|p.id!=*src&&ids.contains(&p.id)){
            let before=p.snapshot(&format!("跟随 · {label}"));
            set_param(&mut p.params,key,value);
            if p.params!=before.params{
                p.history.push(before);
                p.mark_recipe_dirty();
                total+=1;
            }
        }
        if total!=0{
            self.status=format!("跟随调色 · {label} · {total} 张");
            self.mark_autosave_dirty();
        }
    }

    pub(crate) fn sync_params_to_targets(&mut self) { self.sync_params_to_targets_scoped(0); }

    pub(crate) fn sync_framepick_group(&mut self, index: usize) {
        let Some(src)=self.photos.get(index) else {return};
        let Some(meta)=src.framepick.as_ref().filter(|m|m.group>0) else {return};
        let group=meta.group;
        let targets:Vec<_>=self.photos.iter().filter(|p|p.id!=src.id &&
            p.framepick.as_ref().is_some_and(|m|meta.same_group(m))).map(|p|p.id).collect();
        let count=self.sync_groups_from(index,&targets,&[15,16,17,18,21],"拾帧同组调色");
        self.status=format!("拾帧第 {group} 组 · 已同步调色到 {count} 张");
    }

    fn sync_groups_from(&mut self,index:usize,targets:&[PhotoId],groups:&[u8],label:&str)->usize {
        let Some(src)=self.photos.get(index) else {return 0};
        let source=src.params.clone();
        let cube=(src.cube.clone(),src.cube_name.clone(),src.cube_path.clone());
        let targets:std::collections::HashSet<_>=targets.iter().copied().collect();
        let mut changed=0;
        for photo in self.photos.iter_mut().filter(|p|targets.contains(&p.id)) {
            let before=photo.snapshot(label);
            match groups{
                [250]=>{photo.params.sewn_c=source.sewn_c;photo.params.sediao_c=source.sediao_c;}
                [251]=>photo.params.exposure_c=source.exposure_c,
                _=>photo.params.sync_groups(&source,groups),
            }
            if groups.contains(&3) && photo.params.color_profile != before.params.color_profile {
                photo.reference = None;
                photo.reference_name.clear();
            }
            if groups.contains(&14) {
                (photo.cube,photo.cube_name,photo.cube_path)=cube.clone();
            }
            if photo.params==before.params && photo.cube_path==before.cube_path && photo.cube_name==before.cube_name &&
                match (&photo.cube,&before.cube){(Some(a),Some(b))=>Arc::ptr_eq(a,b),(None,None)=>true,_=>false} {continue;}
            photo.history.push(before);
            photo.mark_recipe_dirty();
            changed+=1;
        }
        if changed>0 { self.mark_autosave_dirty(); }
        changed
    }

    pub(crate) fn sync_params_to_targets_scoped(&mut self, scope: u8) {
        let Some(src) = self.photos.get(self.current) else { return };
        let src_id = src.id;
        let source_params=src.params.clone();
        let crop = src.crop;
        let targets: Vec<PhotoId> = if !self.selected.is_empty() {
            self.selected.iter().copied().filter(|id| *id != src_id).collect()
        } else {
            self.visible_indices()
                .into_iter()
                .map(|i| self.photos[i].id)
                .filter(|id| *id != src_id)
                .collect()
        };
        let count=if scope==0 {
            let filter=FilterSlot::capture(src);
            self.apply_params_to_ids(&targets,&source_params,crop,"同步参数",Some(&filter))
        } else {
            self.sync_groups_from(self.current,&targets,&[scope],"同步选择项")
        };
        self.status = format!("已将当前参数同步到 {count} 张照片");
    }

    // -----------------------------------------------------------------------
    // Multi-face detection & selection
    // -----------------------------------------------------------------------

    pub(crate) fn start_faces_detect(&mut self) {
        let Some(photo) = self.photo() else { return };
        if self.faces_task.as_ref().is_some_and(|(key, _)| *key == photo.detection_key()) {
            return;
        }
        #[cfg(feature = "ort")]
        {
            let Some(model) = lumacore::face::default_model() else {
                if let Some(p) = self.photo_mut() {
                    p.faces_probed = true;
                }
                self.status = "未找到 YuNet 人脸模型".into();
                return;
            };
            let id = photo.detection_key();
            let crop = photo.crop;
            let base = Arc::clone(&photo.base);
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let base = if crop.is_identity() { base } else { Arc::new(crop.apply(&base)) };
                let res = lumacore::face::detect_faces(&base, &model).map(|list| {
                    list.into_iter()
                        .map(|d| DetectedFace {
                            anchors: Anchors {
                                left_eye: d.anchors.left_eye,
                                right_eye: d.anchors.right_eye,
                                nose: d.anchors.nose,
                                chin: d.anchors.chin,
                                ..Default::default()
                            },
                            bbox: d.bbox,
                        })
                        .collect()
                });
                let _ = tx.send(res);
            });
            self.faces_task = Some((id, rx));
        }
        #[cfg(not(feature = "ort"))]
        {
            if let Some(p) = self.photo_mut() {
                p.faces_probed = true;
            }
            self.status = "当前构建未启用 ONNX 人脸检测".into();
        }
    }

    fn faces_poll(&mut self) {
        let Some((id, rx)) = self.faces_task.take() else { return };
        match rx.try_recv() {
            Ok(result) => {
                if let Some(photo) = self.photos.iter_mut().find(|p| p.detection_key() == id) {
                    photo.faces_probed = true;
                    match result {
                        Ok(list) => {
                            let n = list.len();
                            photo.detected_faces = list;
                            if n > 0 && photo.anchors.is_none() {
                                photo.anchors = Some(photo.detected_faces[0].anchors);
                                photo.mark_recipe_dirty();
                            }
                            photo.active_face_idx = photo.detected_faces.iter()
                                .position(|f| Some(f.anchors) == photo.anchors);
                            self.status = if n == 0 {
                                "未检测到人脸".into()
                            } else {
                                format!("检测到 {n} 张人脸")
                            };
                        }
                        Err(e) => self.status = format!("人脸检测失败：{e}"),
                    }
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => self.faces_task = Some((id, rx)),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
        }
    }

    pub(crate) fn select_detected_face(&mut self, idx: usize) {
        let Some(face) = self.photo().and_then(|p| p.detected_faces.get(idx)).copied() else {
            return;
        };
        self.edit_current("切换目标人脸", false, |p| {
            p.active_face_idx = Some(idx);
            p.anchors = Some(face.anchors);
        });
        self.status = format!("已选中人脸 #{}", idx + 1);
    }

    // -----------------------------------------------------------------------
    // User Presets, LUTs, and Project Persistence
    // -----------------------------------------------------------------------

    pub(crate) fn commit_user_presets(&mut self, next: UserPresetStore) -> bool {
        if let Some(path) = self.user_presets_path.as_deref() {
            if let Err(e) = next.save_if_current(path, &self.user_presets) {
                self.note(format!("预设库未更新，{e}"));
                return false;
            }
        }
        self.user_presets = next;
        self.preset_thumbs_for = None;
        true
    }

    pub(crate) fn import_user_preset_file(&mut self, path: &Path) {
        let fallback = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "导入预设".into());
        match std::fs::read_to_string(path)
            .map_err(|e| format!("读取失败：{e}"))
            .and_then(|text| crate::user_presets::parse_preset_json(&text, &fallback))
        {
            Ok((name, params)) => {
                let mut store = self.user_presets.clone();
                let saved = store.add(name, params).name.clone();
                if !self.commit_user_presets(store) { return; }
                self.preset_drawer_tab = 1;
                self.status = format!("已导入预设「{saved}」");
            }
            Err(e) => self.note(format!("导入预设失败：{e}")),
        }
    }

    pub(crate) fn load_cube_file(&mut self, path: &Path) {
        match std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|text| CubeLut::parse(&text))
        {
            Ok(lut) => {
                let fname = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.edit_current("色表", false, |p| {
                    p.cube_name = fname.clone();
                    p.cube_path = Some(path.to_path_buf());
                    p.cube = Some(Arc::new(lut));
                });
                self.status = format!("已加载滤镜：{fname}");
            }
            Err(reason) => self.note(format!("色表读取失败：{reason}")),
        }
    }

    pub(crate) fn save_project_dialog(&mut self) {
        let Some(photo) = self.photos.get(self.current) else {
            self.status = "没有可保存的工程".into();
            return;
        };
        let default_name = photo
            .path
            .file_stem()
            .map(|s| format!("{}{}.lumaisle.json", s.to_string_lossy(),photo.variant_suffix()))
            .unwrap_or_else(|| "project.lumaisle.json".into());
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("光屿修图工程", &["json"])
            .save_file()
        {
            self.save_project_to(&path);
        }
    }

    pub(crate) fn project_snapshot(&self,photo:&Photo)->lumacore::project::Project {
        let mut project = lumacore::project::Project {
            version: 1,
            source_sha256: None,
            document_paths: false,
            edit_versions: photo.history.versions.clone(),
            raw:photo.raw.clone(),
            source: std::path::absolute(&photo.path).unwrap_or_else(|_| photo.path.clone()),
            working_px: self.working_px,
            crop: photo.crop,
            params: photo.params_for_save(),
            liquify: photo.liquify.clone(),
            anchors: photo.anchors,
            cube: photo.cube_path.as_deref().map(lumacore::cube::classic::saved_path),
            packs: Vec::new(),
            rating: photo.rating,
            color_tag: photo.color_tag.map(|t| t.key().to_string()),
            framepick: photo.framepick.clone(),
            variant:photo.variant,
            metadata:photo.metadata.clone(),
            export: self.export_settings(self.format),
        };
        project.record_packs(&self.catalog);
        project
    }

    pub(crate) fn save_project_to(&mut self, path: &Path) -> bool {
        let Some(photo) = self.photos.get(self.current) else { return false };
        let project=self.project_snapshot(photo);
        match project.save(path) {
            Ok(()) => {
                self.note(format!("工程已保存：{}", path.display()));
                true
            }
            Err(reason) => {
                self.note(format!("保存失败：{reason}"));
                false
            }
        }
    }

    pub(crate) fn open_project_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("工程 · 拾帧清单 · XMP · 照片目录", &["json","xmp","acr","lrcat","lumalib"])
            .pick_file()
        {
            self.open_project_file(&path);
        }
    }

    pub(crate) fn open_project_file(&mut self, path: &Path) -> bool {
        if path.extension().is_some_and(|e|e.eq_ignore_ascii_case("xmp")||e.eq_ignore_ascii_case("acr")){self.read_sidecar(path);return true;}
        if path.extension().is_some_and(|e|e.eq_ignore_ascii_case("lrcat")||e.eq_ignore_ascii_case("lumalib")){self.open_lr_catalog(path.to_owned());return true;}
        if lumacore::framepick::is_manifest(path) { return self.open_framepick_manifest(path); }
        match self.apply_project_file(path, false, true) {
            Ok(()) => true,
            Err(reason) => {
                self.note(format!("打开工程失败：{reason}"));
                false
            }
        }
    }

    /// Resolve dependencies as one transaction. Never guess a replacement by basename,
    /// and never open a blocking picker during unattended export or screenshot capture.
    fn resolve_project_assets(project: &mut lumacore::project::Project, use_current: bool,
        interactive: bool) -> Result<(), String> {
        let mut missing = Vec::new();
        let mismatch = !use_current && project.source.is_file()
            && project.verify_source(&project.source).is_err();
        for (kind, file) in project.asset_paths_mut() {
            if kind == "原图" && use_current { continue; }
            if !file.is_file() || (kind == "原图" && mismatch) {
                missing.push((kind, file));
            }
        }
        if missing.is_empty() { return Ok(()); }
        let details = missing.iter().map(|(kind, file)| format!("{kind} · {}", file.display()))
            .collect::<Vec<_>>().join("\n");
        let title = if mismatch { "原图内容与保存时不符" } else { "找不到工程文件" };
        if !interactive {
            return Err(format!("{title}，请重新关联：\n{details}"));
        }
        let next = rfd::MessageDialog::new()
            .set_title("重新关联工程文件")
            .set_description(format!("{title}\n{details}\n\n逐项选择原文件后打开。旧工程没有原图校验值，请核对照片。取消将保留当前工作区。"))
            .set_buttons(rfd::MessageButtons::OkCancel)
            .show();
        if next != rfd::MessageDialogResult::Ok { return Err("已取消关联".into()); }
        for (kind, file) in missing {
            let selected = rfd::FileDialog::new()
                .set_title(format!("重新关联{kind} · {}", file.file_name().unwrap_or_default().to_string_lossy()))
                .pick_file().ok_or("已取消关联")?;
            *file = selected;
        }
        if !use_current && !project.source.as_os_str().is_empty() {
            project.verify_source(&project.source)?;
        }
        Ok(())
    }

    fn apply_project_file(&mut self, path: &Path, use_current: bool, record: bool) -> Result<(), String> {
        let (mut project, params_only) = lumacore::project::Project::load_for_render(path)?;
        let notes = project.stale_packs(&self.catalog);

        // Early projects stored the display name of a catalog LUT instead of a path.
        if let Some(asset) = &mut project.cube {
            if !lumacore::cube::classic::is_reference(asset)&&!asset.is_file() {
                if let Some(lut) = self.catalog.luts.iter().find(|l| asset.file_name() == Some(l.name.as_ref())) {
                    *asset = lut.path.clone();
                }
            }
        }
        let interactive = !cfg!(test) && !self.quit_after_export && self.auto_export.is_none()
            && self.auto_screenshot.is_none();
        Self::resolve_project_assets(&mut project, use_current, interactive)?;
        let cube = project.load_cube(None)?;
        let cube_name = self.cube_label(project.cube.as_deref());

        // Resolve all fallible inputs before switching photos or changing any settings.
        if !use_current && !project.source.as_os_str().is_empty() {
            if !project.source.is_file() {
                return Err(format!("找不到原图 {}", project.source.display()));
            }
            let absolute = std::path::absolute(&project.source).map_err(|e| e.to_string())?;
            let same_path = |p: &Photo| p.variant==project.variant && (p.path == project.source
                || std::path::absolute(&p.path).is_ok_and(|path| path == absolute));
            let existing = if self.photo().is_some_and(same_path) {
                Some(self.current)
            } else {
                self.photos.iter().position(same_path)
            };
            let target = match existing {
                Some(idx) => idx,
                None => {
                    let id = self.alloc_photo_id();
                    let (photo, source) = Photo::open(id, &project.source)?;
                    self.source_cache.insert(photo.path.clone(), source);
                    self.photos.push(photo);
                    self.photos.len() - 1
                }
            };
            let prev = self.photo().map(|_| self.current);
            self.switch_to(target, prev);
        }
        let photo = self.photos.get_mut(self.current).ok_or("请先打开要应用参数的图片")?;
        if use_current && !params_only && !project.liquify.faces.is_empty() && !project.source.as_os_str().is_empty()
            && project.source != photo.path
            && std::fs::canonicalize(&project.source).ok() != std::fs::canonicalize(&photo.path).ok()
            && !(project.source_sha256.is_some() && project.verify_source(&photo.path).is_ok())
        {
            return Err("工程中含有按原图位置保存的分人精修，请打开原工程或用复制参数同步通用设置".into());
        }
        if !params_only {
            project.raw.validate_rgb()?;
            if let Some(profile)=project.raw.camera_profile.as_ref().filter(|p|p.strength>0){
                profile.check_camera(photo.capture.camera.as_deref())?;
            }
        }
        if record {
            let mut before = photo.snapshot("载入工程");
            before.curation = Some((photo.rating, photo.color_tag));
            photo.history.push(before);
        }
        let same_document = !use_current || photo.path == project.source
            || (project.source_sha256.is_some() && !project.edit_versions.is_empty() && project.verify_source(&photo.path).is_ok());
        photo.params = project.params;
        // Never combine a loaded edit with the reference from an earlier edit.
        photo.reference = None;
        photo.reference_name.clear();
        if params_only {
            photo.mark_recipe_dirty();
        } else {
            if !use_current && !project.source.as_os_str().is_empty(){photo.variant=project.variant;}
            if same_document {
                photo.history.versions = std::mem::take(&mut project.edit_versions);
                photo.history.pending_delete = None;
                photo.history.version_name.clear();
            }
            photo.raw=project.raw.for_source(photo.is_raw);
            photo.crop = photo.crop_for_source(project.crop);
            photo.liquify = project.liquify;
            photo.cube = cube;
            photo.cube_name = cube_name;
            photo.cube_path = project.cube;
            photo.metadata=project.metadata;
            photo.rating = project.rating.min(5);
            photo.color_tag = project.color_tag.as_deref().and_then(ColorTag::from_key);
            if !project.source.as_os_str().is_empty() && project.framepick.is_some() &&
                (!use_current || photo.path == project.source || std::fs::canonicalize(&photo.path)
                    .is_ok_and(|src|std::fs::canonicalize(&project.source).ok()==Some(src))) {
                photo.framepick = project.framepick;
            }
            photo.mark_crop_dirty();
            photo.anchors = project.anchors;
            self.crop_before_edit = self.crop_overlay.then_some(photo.crop);
            if !self.film_filter.matches(photo.rating, photo.color_tag)||!self.library.active.accepts(photo) {
                self.library.active=Default::default();
                self.film_filter = FilmFilter::All;
            }
            self.working_px = project.working_px;
            self.format = project.export.format;
            self.quality = project.export.quality;
            self.tiff16 = project.export.tiff_16_bit;
            self.psd16 = project.export.psd_16_bit;
            self.keep_exif = project.export.keep_exif;
            self.long_edge = project.export.long_edge;
            self.super_resolution = project.export.super_resolution;
            self.realplksr=project.export.realplksr;
            self.deblur = project.export.deblur.min(100);
            self.ai_denoise = project.export.ai_denoise.min(100);
            self.portrait_protect=project.export.portrait_protect;
            self.output_sharpen=project.export.output_sharpen;
            self.color_space = project.export.color_space;
            self.watermark = crate::watermark::Editor::from_project(project.export.watermark);
        }
        if record {
            self.mark_autosave_dirty();
        }
        self.note(format!("已载入{}：{}", if params_only { "参数" } else { "工程" }, path.display()));
        for line in notes {
            self.note(line);
        }
        if self.photo().is_some_and(|p| p.params.color_profile.is_none() &&
            effective_param(&p.params, "color_match_strength") > 0.) {
            self.note("旧工程缺少仿色数据，请在 AI 仿色中重新选择参考图或停用仿色".into());
        }
        Ok(())
    }

    pub(crate) fn cube_label(&self, path: Option<&Path>) -> String {
        let Some(path) = path else { return String::new() };
        self.catalog.luts.iter().find(|l| l.path == path)
            .map(|l| l.name.clone())
            .unwrap_or_else(|| path.file_name().unwrap_or_default().to_string_lossy().into_owned())
    }

    // -----------------------------------------------------------------------
    // AI Instruction, Loader, Exporter, History, Removal
    // -----------------------------------------------------------------------

    pub(crate) fn ai_running(&self) -> bool {
        self.ai_task.is_some()
    }

    pub(crate) fn can_submit_ai_request(&self) -> bool {
        !self.ai_running()
            && self.ai_pending.is_none()
            && self.photo().is_some_and(|p|!p.raw_pending())
            && self.layer_scope.is_none_or(|(id,g,n)|self.photo().is_some_and(|p|
                p.id==id && p.recipe_gen==g && n>0 && p.params.image_layers.get(n-1).is_some_and(|l|l.enabled&&l.opacity>0.)))
            && (!self.ai_prompt.trim().is_empty() || self.ai_ref_image.is_some() &&
                (self.ai_send_preview || self.ai_ref_sync_color_match && self.layer_scope.is_none()))
    }

    pub(crate) fn set_ai_model(&mut self, model: String) {
        let clean = model.trim().to_string();
        if clean.is_empty() {
            return;
        }
        if !self.ai_models.iter().any(|m| m == &clean) {
            self.ai_models.insert(0, clean.clone());
        }
        self.ai_model = clean;
    }

    pub(crate) fn add_custom_ai_model(&mut self) -> bool {
        let clean = self.ai_custom_model.trim().to_string();
        if clean.is_empty() {
            return false;
        }
        self.set_ai_model(clean.clone());
        self.ai_custom_model.clear();
        self.status = format!("已切换 AI 模型：{clean}");
        true
    }

    pub(crate) fn start_ai_models_probe(&mut self) {
        if self.ai_models_task.is_some() {
            return;
        }
        let repaint = Arc::clone(&self.repaint_ctx);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let client = lumacore::ai::Client::from_env();
            let res = client.probe();
            let _ = tx.send(res);
            if let Some(ctx) = repaint.get() {
                ctx.request_repaint();
            }
        });
        self.ai_models_task = Some(rx);
        self.status = "正在从网关刷新可用 AI 模型列表…".into();
    }

    pub(crate) fn ai_models_poll(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let Some(rx) = &self.ai_models_task else { return };
        let outcome = match rx.try_recv() {
            Ok(v) => Some(v),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("模型探测线程意外结束".into())),
        };
        let Some(outcome) = outcome else { return };
        self.ai_models_task = None;
        match outcome {
            Ok(found) => {
                let mut added = 0usize;
                for m in found {
                    let clean = m.trim();
                    if !clean.is_empty() && !self.ai_models.iter().any(|x| x == clean) {
                        self.ai_models.push(clean.to_string());
                        added += 1;
                    }
                }
                self.status = format!("已刷新模型列表：共 {} 个可选（新增 {} 个）", self.ai_models.len(), added);
            }
            Err(reason) => {
                self.status = format!("刷新模型失败：{reason}");
            }
        }
    }

    pub(crate) fn load_ai_reference_file(&mut self, path: &Path) -> bool {
        match lumacore::io::load(path) {
            Ok(src) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "参考图".into());
                let thumb = crate::preview::PreviewFrame::from_image_f(&src.working(160));
                let img_arc = Arc::new(src.img);
                if self.ai_ref_sync_color_match {
                    let profile = match lumacore::color_match::Profile::measure(&img_arc) {
                        Ok(profile) => profile,
                        Err(reason) => { self.status = reason; return false; }
                    };
                    self.edit_current("AI参考图", false, |p| {
                        p.params.color_profile = Some(profile);
                        p.reference = Some(Arc::clone(&img_arc));
                        p.reference_name = name.clone();
                    });
                }
                self.ai_ref_image = Some(img_arc);
                self.ai_ref_name = name.clone();
                self.ai_ref_pending_thumb = Some(thumb);
                self.ai_ref_thumb = None;
                self.status = format!("已导入 AI 仿修参考图：{name}");
                true
            }
            Err(reason) => {
                self.status = format!("导入参考图失败：{reason}");
                false
            }
        }
    }

    pub(crate) fn clear_ai_reference(&mut self) {
        let linked = self.ai_ref_image.as_ref().zip(self.photo().and_then(|p| p.reference.as_ref()))
            .is_some_and(|(guide, bound)| Arc::ptr_eq(guide, bound));
        if self.ai_ref_sync_color_match && linked {
            self.edit_current("清除参考图", false, Photo::clear_color_reference);
        }
        self.detach_ai_guide();
    }

    fn detach_ai_guide(&mut self) {
        self.ai_ref_image = None;
        self.ai_ref_name.clear();
        self.ai_ref_thumb = None;
        self.ai_ref_pending_thumb = None;
        self.status = "已清除 AI 仿修参考图".into();
    }

    pub(crate) fn open_layer_assistant(&mut self,index:usize){
        if self.ai_running() || self.ai_pending.is_some(){return;}
        let Some(photo)=self.photo()else{return};
        let Some(l)=index.checked_sub(1).and_then(|i|photo.params.image_layers.get(i))else{return};
        if !l.enabled || l.opacity<=0.{return;}
        self.layer_scope=Some((photo.id,photo.recipe_gen,index));
        self.show_ai_controls=true;
        self.detach_ai_guide();
        self.ai_preview_first=true;
        self.ai_prompt=format!("只精调第 {index} 个图片图层的光线和色调，让合成更自然。保留原有材质和轮廓，底图和其余图层不变。");
    }

    pub(crate) fn apply_trial_and_generate(&mut self,kind:Option<crate::subscription::Portrait>){
        let Some(pending)=&self.ai_pending else{return};
        if pending.blind.is_some(){self.note("先选定 A 或 B，再继续生成".into());return;}
        if !self.target_current(&pending.target) || self.photo().is_none_or(|p|p.id!=pending.target.photo_id){
            self.note("试修对象已变化，未准备生成任务".into());
            return;
        }
        if !self.subscription.available_for_trial(){
            self.note("请先完成或返回现有订阅任务".into());return;
        }
        let Some(photo)=self.photo()else{return};
        let id=photo.id;
        let zoom=pending.zoom_face.and_then(|n|pending.plan.edits.liquify.faces.get(n.checked_sub(1)?)).map(|f|f.bbox);
        let selection=pending.plan.edits.params.local_layers.iter().rposition(|l|l.enabled && l.action==lumacore::local::Action::Grade);
        if kind.is_none() && selection.is_none(){self.note("没有可复用的局部调色蒙版".into());return;}
        self.approve_ai(true);
        if !self.can_undo_ai(){return;}
        self.show_ai_controls=false;
        self.layer_scope=None;
        if let Some(kind)=kind{
            self.portrait_edit(kind,zoom);
        }else if let Some(i)=selection{
            self.subscription.begin(lumacore::studio::Target::Selection(i),"只修复选区内的杂物，匹配现有颜色与光线，保持人物和未选区域。".into(),id);
        }
        self.note("试修已应用。请核对生成选区和附件，尚未发送".into());
    }

    pub(crate) fn persist_taste(&mut self,next:lumacore::ai::guided::portrait::Preferences,remember_undo:bool)->bool{
        let result=self.taste_path.as_deref().ok_or_else(||"没有本机配置目录".to_string()).and_then(|path|next.save(path));
        match result{
            Ok(())=>{
                self.taste_undo=remember_undo.then(||self.taste.clone());
                self.taste=next;
                self.taste_notice=format!("已保存至本机 · {} 次选择",self.taste.choices);
                true
            }
            Err(e)=>{self.taste_notice=format!("偏好未保存。{e}");false}
        }
    }

    pub(crate) fn record_portrait_choice(&mut self,first:bool){
        let Some(p)=self.ai_pending.as_ref()else{return};
        if !self.target_current(&p.target)||self.photo().is_none_or(|f|f.id!=p.target.photo_id)||
           p.vote_saved||p.blind.is_none(){return;}
        let mut next=self.taste.clone();
        if let Err(e)=p.plan.remember_choice(&mut next,first){self.taste_notice=e;return;}
        if self.persist_taste(next,true) {
            self.taste_enabled=true;
            if let Some(p)=self.ai_pending.as_mut(){p.vote_saved=true;}
        }
    }

    pub(crate) fn start_offline_trial(&mut self,path:PathBuf){
        self.local_trial(Some(path));
    }

    pub(crate) fn local_trial(&mut self,path:Option<PathBuf>){
        if self.ai_running()||self.ai_pending.is_some(){return;}
        self.omitted_faces.clear();
        self.start_portrait_trial(path);
    }

    pub(crate) fn landscape_trial(&mut self,style:lumacore::ai::guided::landscape::Style){
        if self.ai_running()||self.ai_pending.is_some(){return;}
        if self.layer_scope.is_some(){self.note("请先退出仅精调图层模式".into());return;}
        let Some(photo)=self.photo()else{self.note("请先打开照片".into());return;};
        if photo.raw_pending(){self.note("请等待显影完成".into());return;}
        let label=format!("本机风光 · {}",style.label());
        let target=AiTarget{photo_id:photo.id,recipe_gen:photo.recipe_gen,source_rev:photo.source_rev,
            crop_rev:photo.crop_rev,working_px:self.working_px,prompt:label.clone(),model:label.clone(),
            ref_name:String::new(),sync_reference:false,preview_first:true};
        let options=self.assistant_options_snapshot(photo);
        let base=Arc::clone(&photo.base);
        let catalog=self.catalog.clone();
        let repaint=Arc::clone(&self.repaint_ctx);
        let amount=self.landscape_amount;
        let regions=self.scenic_regions;
        let (sender,receiver)=std::sync::mpsc::channel();
        let cancel=Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.ai_task=Some(AiTask{target,receiver,cancel:cancel.clone()});
        self.show_ai_controls=true;
        self.note(format!("{label} · 正在本机分析雾感和光影…"));
        std::thread::spawn(move||{
            let result=lumacore::ai::guided::Session::prepare(options,Some(&base),&catalog)
                .and_then(|s|s.landscape_trial(style,amount,regions,&cancel));
            let _=sender.send(result);
            if let Some(ctx)=repaint.get(){ctx.request_repaint();}
        });
    }
    pub(crate) fn dehaze_trial(&mut self){
        self.scenic_panel=true;
        self.landscape_trial(lumacore::ai::guided::landscape::Style::Dehaze);
    }

    pub(crate) fn omit_from_trial(&mut self,index:Option<usize>){
        let Some(p)=self.ai_pending.as_ref()else{return;};
        if self.ai_running() || p.plan.portrait.is_none() || !self.target_current(&p.target)
          || self.photo().is_none_or(|f|f.id!=p.target.photo_id){return;}
        if let Some(n)=index{
            let Some(b)=n.checked_sub(1).and_then(|i|p.plan.edits.liquify.faces.get(i))else{return;};
            if p.plan.portrait.as_ref().is_none_or(|r| r.faces.len()<2 || !r.faces.iter().any(|v|v.index==n)) {return;}
            self.omitted_faces.push(b.bbox);
        } else { self.omitted_faces.clear(); }
        self.ai_pending=None;
        self.start_portrait_trial(None);
    }

    fn start_portrait_trial(&mut self,path:Option<PathBuf>){
        if self.layer_scope.is_some(){self.note("请先退出仅精调图层模式".into());return;}
        let recipe=self.portrait_recipe;
        let automatic=self.portrait_auto;
        let omitted=self.omitted_faces.clone();
        let prefs=if self.taste_enabled {self.taste.clone()}else{Default::default()};
        let label=if path.is_some(){"离线试修".to_string()}else if automatic{"本机人像 · 智能选档".to_string()}else{format!("本机人像 · {}",recipe.style.label())};
        if self.ai_running() || self.ai_pending.is_some(){return;}
        let Some(photo)=self.photo() else{self.note("请先打开照片".into());return};
        if photo.raw_pending(){self.note("请等待显影完成".into());return;}
        let target=AiTarget{photo_id:photo.id,recipe_gen:photo.recipe_gen,
            source_rev:photo.source_rev,crop_rev:photo.crop_rev,working_px:self.working_px,
            prompt:label.clone(),model:label.clone(),ref_name:String::new(),sync_reference:false,preview_first:true};
        let options=self.assistant_options_snapshot(photo);
        let base=Arc::clone(&photo.base);
        let catalog=self.catalog.clone();
        let repaint=Arc::clone(&self.repaint_ctx);
        let (sender,receiver)=std::sync::mpsc::channel();
        let cancel=Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.ai_task=Some(AiTask{target,receiver,cancel:cancel.clone()});
        self.note(format!("{label} · 正在分析当前画面…"));
        self.show_ai_controls=true;
        std::thread::spawn(move ||{
            let meter=path.as_deref().is_none_or(lumacore::ai::guided::uses_portrait_meter);
            let session=if meter{lumacore::ai::guided::Session::prepare_portrait(options,&base,&catalog)}
                else{lumacore::ai::guided::Session::prepare(options,Some(&base),&catalog)};
            let result=session.and_then(|session|match path{
                    Some(path)=>session.replay_file(&path),
                    None=>session.excluding_people(omitted).ranked_portrait(recipe,automatic,&prefs,&cancel),
                });
            let _=sender.send(result);
            if let Some(ctx)=repaint.get(){ctx.request_repaint();}
        });
    }

    pub(crate) fn assistant_options_snapshot(&self,photo:&Photo)->lumacore::batch::BatchOptions{
        let mut options=lumacore::batch::BatchOptions{
            raw:photo.raw.clone(),params:photo.params.clone(),crop:photo.crop,cube:photo.cube.clone(),
            liquify:photo.liquify.clone(), anchors:photo.anchors,reference:photo.reference.clone(),
            working_px:self.working_px,..Default::default()
        };
        crate::runtime::ModelRegistry::global().apply_to(&mut options);
        options
    }

    pub(crate) fn ai_request(&mut self) {
        if !self.can_submit_ai_request() {return;}
        let Some(photo)=self.photo() else{return};
        let instruction=self.ai_prompt.trim().to_string();
        let guide=self.ai_ref_image.clone();
        let only=match self.layer_scope{
            Some((id,revision,index)) if photo.id==id && photo.recipe_gen==revision =>Some(index),
            Some(_)=>{self.note("图片或图层已变动，重新选择精调目标后再试".into());return;},
            None=>None
        };
        let link=self.ai_ref_sync_color_match && guide.is_some() && only.is_none();
        let target=AiTarget{
            photo_id:photo.id, recipe_gen:photo.recipe_gen, source_rev:photo.source_rev,
            crop_rev:photo.crop_rev, working_px:self.working_px,
            prompt:if instruction.is_empty() {"参考图仿修".into()} else {instruction.clone()},
            model:self.ai_model.clone(), ref_name:self.ai_ref_name.clone(),
            sync_reference:link, preview_first:self.ai_preview_first || only.is_some(),
        };
        let options=self.assistant_options_snapshot(photo);
        let base=Arc::clone(&photo.base);
        let catalog=self.catalog.clone();
        let skill=catalog.skill(&self.ai_skill).cloned().unwrap_or_else(||lumacore::ai::default_skill().clone());
        let settings=lumacore::ai::guided::Settings{review:self.ai_review,json_only:self.ai_json_only};
        let mut cfg=lumacore::ai::Config::load();
        cfg.with_image=self.ai_send_preview;
        if !target.model.is_empty(){cfg.model=target.model.clone();cfg.models=vec![cfg.model.clone()];}
        let repaint=Arc::clone(&self.repaint_ctx);
        let (sender,receiver)=std::sync::mpsc::channel();
        let cancel=Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.ai_task=Some(AiTask{target,cancel:cancel.clone(),receiver});
        std::thread::spawn(move ||{
            let client=lumacore::ai::Client::new(cfg);
            let started=std::time::Instant::now();
            let result=lumacore::ai::guided::Session::prepare(options,Some(&base),&catalog)
                .and_then(|s|if let Some(index)=only{s.restrict_layer(index)}else{Ok(s)})
                .and_then(|s|s.run(&client,&skill,&instruction,guide.as_ref(),link,settings,&cancel));
            if let Some(path)=lumacore::ai::log_path() {
                let config=client.config();
                lumacore::ai::record(&path,&lumacore::ai::CallRecord{
                    at:lumacore::ai::now(),
                    model:result.as_ref().map(|r|r.model.clone()).unwrap_or_else(|_|config.model.clone()),
                    skill:skill.id.clone(),prompt_chars:instruction.chars().count(),
                    image:config.with_image,ms:started.elapsed().as_millis() as u64, ok:result.is_ok(),
                    changes:result.as_ref().map_or(0,|r|r.changes.len()),
                    summary:result.as_ref().map(|r|r.note()).unwrap_or_default(),
                    error:if result.is_err(){"修图未完成".into()}else{String::new()},
                });
            }
            let _=sender.send(result);
            if let Some(ctx)=repaint.get(){ctx.request_repaint();}
        });
        self.note(if settings.review {"正在试修，随后将用渲染结果回看一次".into()}else{"正在生成修图方案并在本机试修".into()});
    }

    pub(crate) fn stop_ai(&mut self){
        if let Some(task)=self.ai_task.take(){
            task.cancel.store(true,std::sync::atomic::Ordering::Release);
            self.note("已停止等待，未应用改动。已经发出的请求仍可能计入额度".into());
        }
    }

    fn target_current(&self,t:&AiTarget)->bool{
        self.working_px==t.working_px && self.photos.iter().any(|p|
            p.id==t.photo_id && p.recipe_gen==t.recipe_gen && p.source_rev==t.source_rev && p.crop_rev==t.crop_rev)
    }

    fn ai_poll(&mut self) {
        use std::sync::mpsc::TryRecvError;
        if self.ai_pending.as_ref().is_some_and(|p|!self.target_current(&p.target)){
            self.ai_pending=None;
            self.note("照片或处理尺寸已更改，旧试修结果已失效".into());
        }
        let Some(task)=&self.ai_task else{return};
        let result=match task.receiver.try_recv(){
            Ok(v)=>v,Err(TryRecvError::Empty)=>{
                if !self.target_current(&task.target){
                    task.cancel.store(true,std::sync::atomic::Ordering::Release);
                }
                return;
            }
            Err(TryRecvError::Disconnected)=>Err("后台请求意外结束".into())
        };
        let Some(task)=self.ai_task.take() else{return};
        if (task.target.preview_first || result.as_ref().is_ok_and(|r|!r.warning.is_empty()))
            && self.target_current(&task.target){
            if let Ok(plan)=result {
                let blind = (self.blind_portrait && plan.portrait_pair().is_some()).then(AiPending::shuffle);
                let view = if self.photo().is_some_and(|p| p.id == task.target.photo_id) {
                    TrialView {
                        zoom: self.zoom,
                        pan: self.pan,
                        image_size: self.last_photo_target.map(|rect| rect.size()),
                        ..Default::default()
                    }
                } else { TrialView::default() };
                self.ai_pending = Some(AiPending {
                    target: task.target, plan, thumbs: None, zoom_face: None, blind,
                    vote_saved: false, loupe: egui::pos2(0.50, 0.47), view,
                });
                self.show_ai_controls=true;
                self.note("试修已完成，确认前保留现有照片".into());
                return;
            }
        }
        self.commit_ai(task.target,result);
    }

    pub(crate) fn approve_ai(&mut self,apply:bool){
        if apply && self.ai_pending.as_ref().is_some_and(|p|p.blind.is_some()) {
            self.note("请先完成盲选或返回普通对照".into());return;
        }
        if apply && self.ai_pending.as_ref().is_some_and(|p|self.photo().is_none_or(|f|f.id!=p.target.photo_id)){
            self.note("请先切回提交试修的照片".into());
            return;
        }
        let Some(p)=self.ai_pending.take() else{return};
        if apply{self.commit_ai(p.target,Ok(p.plan));}
        else{self.note("已放弃试修，照片保持不变".into());}
    }

    fn commit_ai(&mut self,target:AiTarget,result:Result<lumacore::ai::guided::Outcome,String>){
        let result=if self.target_current(&target){result}else{Err("生成期间照片或处理尺寸已修改，未应用 AI 方案".into())};
        let mut ok=false;
        let mut model=target.model;
        let mut chips=Vec::new();
        let line=match result {
            Err(reason)=>format!("AI 未应用 · {reason}"),
            Ok(plan)=>{
                let Some(photo)=self.photos.iter_mut().find(|p|p.id==target.photo_id) else{return};
                let note=plan.note();
                model=plan.model;
                let snapshot=photo.snapshot("AI 修图");
                if let Some(look)=plan.edits.cube.as_ref().and_then(|table|table.builtin.as_deref()).and_then(lumacore::cube::classic::by_id){
                    photo.cube_path=Some(look.path());
                    photo.cube_name=look.name.clone();
                    photo.cube=plan.edits.cube;
                }
                photo.params=plan.edits.params;
                photo.liquify=plan.edits.liquify;
                if target.sync_reference{
                    photo.reference=plan.edits.reference;
                    photo.reference_name=target.ref_name.clone();
                }
                chips=plan.changes.iter().map(|v| AiChangeChip{
                    key:v.name.clone(),label:crate::panel::describe(&v.name).0.to_string(),
                    before:v.before,after:v.after,
                    was_absent:is_other_param(&v.name)&&!snapshot.params.other.contains_key(&v.name)
                }).collect();
                photo.mark_recipe_dirty();
                if let Some((id,revision,_))=&mut self.layer_scope{
                    if *id==target.photo_id{*revision=photo.recipe_gen;}
                }
                self.ai_undo=Some((target.photo_id,photo.recipe_gen,snapshot.clone()));
                photo.history.push(snapshot);
                self.autosave_dirty_at=Some(std::time::Instant::now());
                ok=true;
                if plan.summary.is_empty(){note}else{format!("{note} · {}",plan.summary)}
            }
        };
        self.ai_history.push(AiHistoryEntry{
            photo_id:target.photo_id,prompt:target.prompt,model,ref_name:target.ref_name,result_line:line.clone(),ok,changes:chips,
        });
        if self.ai_history.len()>20{self.ai_history.remove(0);}
        self.note(line);
    }

    pub(crate) fn can_undo_ai(&self) -> bool {
        matches!((&self.ai_undo, self.photo()), (Some((id, generation, _)), Some(p))
            if p.id == *id && p.recipe_gen == *generation)
    }

    pub(crate) fn undo_ai(&mut self) {
        if self.can_undo_ai() {
            self.ai_compare_held = false;
            self.do_undo();
            self.note("已撤销 AI 改动".into());
        }
    }

    pub(crate) fn revert_ai_change(&mut self, entry_idx: usize, chip_idx: usize) -> bool {
        let Some(photo) = self.photo() else { return false };
        let Some(chip) = self
            .ai_history
            .get(entry_idx)
            .filter(|entry| entry.photo_id == photo.id)
            .and_then(|e| e.changes.get(chip_idx))
            .filter(|chip| chip.can_revert(&photo.params))
            .cloned()
        else {
            return false;
        };
        let reverted = self.edit_current(&format!("还原 {}", chip.label), false, |p| {
            if chip.was_absent {
                p.params.other.remove(&chip.key);
            } else {
                set_param(&mut p.params, &chip.key, chip.before);
            }
        });
        if reverted {
            self.status = format!("已还原 AI 单项改动：{} → {:.0}", chip.label, chip.before.round());
        }
        reverted
    }

    fn open_dialog(&mut self) {
        use crate::watch::PLAIN;
        let raw: Vec<&str> = lumacore::io::RAW_EXTENSIONS.to_vec();
        let mut all: Vec<&str> = PLAIN.to_vec();
        all.extend_from_slice(&raw);
        let picked = rfd::FileDialog::new()
            .add_filter("所有支持图片", &all)
            .add_filter("相机 RAW", &raw)
            .add_filter("普通图片", PLAIN)
            .pick_files();
        if let Some(paths) = picked {
            self.loader.submit(paths);
        }
    }

    pub(crate) fn open_framepick_dialog(&mut self) {
        let picked = rfd::FileDialog::new()
            .add_filter("拾帧选片清单", &["framepick.json"])
            .add_filter("JSON", &["json"])
            .pick_file();
        if let Some(path) = picked {
            self.open_framepick_manifest(&path);
        }
    }

    pub(crate) fn open_framepick_manifest(&mut self, path: &Path) -> bool {
        if !lumacore::framepick::is_manifest(path) {
            self.note("请打开 .framepick.json 拾帧清单".into());
            return false;
        }
        self.enqueue_manifest(path);
        true
    }

    fn enqueue_manifest(&mut self,path:&Path) {
        self.pending_manifests += 1;
        self.loader.submit_manifest(path.to_owned());
        self.status = "正在读取拾帧清单…".into();
    }

    fn loader_poll(&mut self) {
        for ev in self.loader.drain() {
            match ev {
                crate::loader::LoadEvent::Loaded(loaded) => {
                    let catalog=loaded.catalog.is_some();
                    let watched = !catalog && loaded.framepick.is_none() && self.folder_watch.take(&loaded.path);
                    if watched && self.photos.iter().any(|p| p.path == loaded.path) {
                        continue;
                    }
                    let id = self.alloc_photo_id();
                    let (mut photo, source) = Photo::from_loaded(id, *loaded);
                    let from_list=catalog||photo.framepick.is_some();
                    if from_list {
                        self.mark_autosave_dirty();
                        if !self.focused_import {
                            self.show_filmstrip=true;
                            self.film_filter=FilmFilter::All;
                            self.library.active=Default::default();
                        }
                    }
                    self.source_cache.insert(photo.path.clone(), source);
                    let prev = (!self.photos.is_empty() && self.current < self.photos.len()).then_some(self.current);
                    self.log_line(format!("已打开 {}", photo.path.display()));
                    self.status = format!("已导入 {}", photo.path.file_name().unwrap_or_default().to_string_lossy());
                    let saved = if from_list {None} else {self.take_restore(&photo.path)};
                    if !catalog&&saved.is_none(){
                        if let Err(err)=self.raw_ui.configure(&mut photo){self.note(err);}
                    }
                    self.photos.push(photo);
                    let last = self.photos.len() - 1;
                    if let Some(saved) = saved {
                        self.restore_recipe(last, saved);
                    }
                    let visible = self.film_visible(&self.photos[last]);
                    // Only focus the first visible arrival. Later files must not reset a user's zoom or selection.
                    if visible && ((!watched && !self.focused_import) || prev.is_none()) {
                        self.switch_to(last, prev);
                        self.focused_import = true;
                        self.reveal_current_thumb = true;
                    } else if prev.is_none() {
                        self.reconcile_current_with_filter();
                    }
                }
                crate::loader::LoadEvent::Failed { path, reason } => {
                    self.folder_watch.take(&path);
                    if let Some(saved) = self.take_restore(&path) {
                        self.autosave_offer.get_or_insert_with(Default::default).photos.push(saved);
                    }
                    self.note(format!("打开失败：{}：{reason}", path.display()));
                }
                crate::loader::LoadEvent::Finished => self.focused_import = false,
                crate::loader::LoadEvent::CatalogFinished(done,failed)=>{
                    self.focused_import=false;
                    self.note(format!("目录 · 已载入 {done} 张，原片或滤镜读取失败 {failed} 张"));
                }
                crate::loader::LoadEvent::ManifestFinished(summary) => {
                    self.focused_import = false;
                    self.pending_manifests = self.pending_manifests.saturating_sub(1);
                    self.note(summary);
                }
            }
        }
        let (done, total) = self.loader.progress();
        self.loading = if done < total { (done, total) } else { (0, 0) };
    }

    pub(crate) fn export_settings(&self, format: Format) -> ExportSettings {
        ExportSettings {
            format,
            quality: self.quality,
            tiff_16_bit: self.tiff16,
            psd_16_bit: self.psd16,
            long_edge: self.long_edge,
            super_resolution: self.super_resolution,
            realplksr: self.realplksr,
            deblur: self.deblur,
            ai_denoise: self.ai_denoise,
            portrait_protect: self.portrait_protect,
            output_sharpen: self.output_sharpen,
            keep_exif: self.keep_exif,
            color_space: self.color_space,
            watermark: self.watermark.snapshot(),
        }
    }

    pub(crate) fn current_export_size(&self, original: bool) -> Result<lumacore::batch::ExportSize, String> {
        let photo = self.photo().ok_or("没有可以导出的图片")?;
        let settings = ExportSettings {
            format: self.format,
            long_edge: if original { None } else { self.long_edge },
            super_resolution: !original && self.super_resolution,
            ..Default::default()
        };
        let px = if original { lumacore::project::ORIGINAL_SIZE } else { self.working_px };
        lumacore::batch::export_size(photo.source_dims, &photo.crop, px, &settings)
    }

    pub(crate) fn export_summary(&self, size: lumacore::batch::ExportSize) -> String {
        let (w, h) = self.photo().map(|p| p.source_dims).unwrap_or_default();
        let mut text = format!("原图 {w}×{h}");
        if size.cropped != (w, h) {
            text.push_str(&format!(" → 裁切旋转后 {}×{}", size.cropped.0, size.cropped.1));
        }
        text.push_str(&format!(" → 导出 {}×{}", size.output.0, size.output.1));
        if size.working != size.cropped && size.working.0.max(size.working.1) == self.working_px as usize {
            text.push_str(" · 受工作分辨率限制");
        }
        if self.long_edge.is_some_and(|cap| size.output.0.max(size.output.1) == cap as usize
            && (size.output != size.cropped || self.super_resolution)) {
            text.push_str(" · 受导出长边限制");
        }
        if self.super_resolution && size.output.0.max(size.output.1) > size.working.0.max(size.working.1) {
            text.push_str(" · 超分辨率");
        }
        text
    }

    pub(crate) fn export_job(&mut self, index: usize, output: PathBuf) -> Option<crate::export::ExportJob> {
        let photo = self.photos.get(index)?;
        let format = Format::from_path(&output).unwrap_or(self.format);
        let mut options = BatchOptions {
            raw:photo.raw.clone(),
            params: photo.params.clone(),
            crop: photo.crop,
            export: self.export_settings(format),
            cube: photo.cube.clone(),
            liquify: photo.liquify.clone(),
            anchors: photo.anchors,
            reference: photo.reference.clone(),
            working_px: self.working_px,
            ..Default::default()
        };
        crate::runtime::ModelRegistry::global().apply_to(&mut options);
        let cached = if photo.raw.neutral() {
            photo.mem_source.clone().or_else(||self.source_cache.get(&photo.path))
        } else { None };
        let display_name = photo
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| format!("照片 {}", index + 1));
        Some(crate::export::ExportJob {
            photo_id: photo.id.0,
            display_name,
            source_path: photo.path.clone(),
            cached_source: cached,
            output_path: output,
            options,
        })
    }

    pub(crate) fn export_selection(&mut self, index: usize, cutout: bool) {
        use lumacore::batch::SelectionPng;
        let Some(photo) = self.photo() else { return };
        let stem = photo.path.file_stem().unwrap_or_default().to_string_lossy();
        let kind = if cutout { "抠图" } else { "蒙版" };
        let Some(path) = rfd::FileDialog::new().add_filter("PNG", &["png"])
            .set_file_name(format!("{stem}-{kind}{}.png", index+1)).save_file() else { return };
        if Format::from_path(&path) != Some(Format::Png) || path == photo.path {
            self.note("请另选一个 PNG 文件名，保留原图".into());
            return;
        }
        if let Some(mut job) = self.export_job(self.current, path.clone()) {
            job.options.selection = Some(if cutout { SelectionPng::Cutout(index) } else { SelectionPng::Mask(index) });
            job.options.export.long_edge = None;
            self.export_marks.insert(PhotoId(job.photo_id), 1);
            self.note(format!("已加入{kind}导出队列 · {}", path.display()));
            self.exporter.submit(vec![job]);
        }
    }

    fn export_to(&mut self, path: &Path) {
        self.export_one(path, false);
    }

    fn export_one(&mut self, path: &Path, original: bool) {
        if self.photo().is_none() {
            self.note("没有可以导出的图片".into());
            return;
        }
        if let Err(reason) = self.photos.iter().try_for_each(|photo| lumacore::batch::ensure_output_not_source(&photo.path, path)) {
            self.note(reason);
            return;
        }
        self.export_hint_dismissed = false;
        match self.export_job(self.current, path.to_path_buf()) {
            Some(mut job) => {
                if original {
                    job.options.working_px = lumacore::project::ORIGINAL_SIZE;
                    job.options.export.long_edge = None;
                    job.options.export.super_resolution = false;
                    job.options.export.realplksr = false;
                }
                self.export_marks.insert(PhotoId(job.photo_id), 1);
                self.note(format!("已加入导出队列：{}", path.display()));
                self.exporter.submit(vec![job]);
            }
            None => self.note("没有可以导出的图片".into()),
        }
    }

    pub(crate) fn export_batch(&mut self, dir: PathBuf) {
        use crate::export::Scope;
        let indices: Vec<usize> = match self.batch_export.scope {
            Scope::All => (0..self.photos.len()).collect(),
            Scope::Visible => self.visible_indices(),
            Scope::Selected => self.photos.iter().enumerate()
                .filter_map(|(i, photo)| self.selected.contains(&photo.id).then_some(i))
                .collect(),
        };
        let mut jobs = Vec::new();
        for (position, index) in indices.into_iter().enumerate() {
            let p=&self.photos[index];
            let suffix=if self.batch_export.rename{String::new()}else{p.variant_suffix()};
            let stem=format!("{}{suffix}",self.batch_export.stem(&p.path,position));
            let out = dir.join(format!("{stem}.{}",self.format.extension()));
            if let Some(job) = self.export_job(index, out) {
                self.batch_export.expand(job,&dir,&stem,&mut jobs);
            }
        }
        if jobs.is_empty() {
            self.note("没有可以导出的图片".into());
            return;
        }
        self.export_hint_dismissed = false;
        for job in &jobs {
            self.export_marks.insert(PhotoId(job.photo_id), 1);
        }
        self.note(format!("已加入导出队列 · {} 个文件", jobs.len()));
        self.exporter.submit_new(jobs);
    }

    pub(crate) fn stage_label(stage: Option<crate::export::ExportStage>) -> &'static str {
        match stage {
            Some(crate::export::ExportStage::Queued) => "排队中",
            Some(crate::export::ExportStage::Decoding) => "解码中",
            Some(crate::export::ExportStage::Rendering) => "渲染中",
            Some(crate::export::ExportStage::Encoding) => "编码中",
            Some(crate::export::ExportStage::Writing) => "写盘中",
            None => "空闲",
        }
    }

    pub(crate) fn edit_current(&mut self, label: &str, crop: bool, f: impl FnOnce(&mut Photo)) -> bool {
        let Some(photo) = self.photos.get_mut(self.current) else { return false };
        let before = photo.snapshot(label);
        photo.history.push(before);
        f(photo);
        if crop {
            photo.mark_crop_dirty();
        } else {
            photo.mark_recipe_dirty();
        }
        self.mark_autosave_dirty();
        true
    }

    fn step_history(&mut self, redo: bool) {
        let Some(photo) = self.photos.get_mut(self.current) else { return };
        let pos = photo.history.len();
        let step = if redo { pos+1 } else { pos.saturating_sub(1) };
        let mut current = photo.snapshot("");
        current.curation=Some((photo.rating,photo.color_tag));
        let target = photo.history.seek(step,current);
        match target {
            Some(snap) => {
                photo.apply_snapshot(snap);
                self.mark_autosave_dirty();
                self.status = if redo { "已重做" } else { "已撤销" }.into();
            }
            None => self.status = if redo { "没有可重做的操作" } else { "没有可撤销的操作" }.into(),
        }
    }

    pub(crate) fn do_undo(&mut self) {
        self.step_history(false);
    }

    fn do_redo(&mut self) {
        self.step_history(true);
    }

    fn copy_params(&mut self) {
        let Some(photo) = self.photos.get(self.current) else { return };
        let saved=(photo.params.clone(),photo.crop);
        self.copied_filter=Some(FilterSlot::capture(photo));
        self.clipboard=Some(saved);
        self.status = "已复制当前参数".into();
    }

    fn copy_params_from(&mut self, index: usize) {
        let Some(photo) = self.photos.get(index) else { return };
        let saved=(photo.params.clone(),photo.crop);
        self.copied_filter=Some(FilterSlot::capture(photo));
        self.clipboard=Some(saved);
        self.status = "已复制参数".into();
    }

    fn paste_params(&mut self) {
        let Some((params, crop)) = self.clipboard.clone() else {
            self.status = "剪贴板为空".into();
            return;
        };
        let targets: Vec<PhotoId> = if self.selected.is_empty() {
            self.photo().map(|p| p.id).into_iter().collect()
        } else {
            self.selected.iter().copied().collect()
        };
        self.paste_params_to_ids(&targets, &params, crop);
    }

    fn paste_params_to_ids(&mut self, targets: &[PhotoId], params: &Params, crop: Crop) {
        let filter=self.copied_filter.clone();
        let pasted = self.apply_params_to_ids(targets, params, crop, "粘贴参数",filter.as_ref());
        self.status = format!("已粘贴参数到 {pasted} 张照片");
    }

    fn apply_params_to_ids(&mut self, targets: &[PhotoId], params: &Params, crop: Crop, label: &str,filter:Option<&FilterSlot>) -> usize {
        let targets: std::collections::HashSet<_> = targets.iter().copied().collect();
        let mut pasted = 0;
        for photo in self.photos.iter_mut().filter(|p| targets.contains(&p.id)) {
            let crop = photo.crop_for_source(crop);
            let crop_changed = self.paste_with_crop && photo.crop != crop;
            if !crop_changed && photo.params == *params && filter.is_none_or(|f|f.same(photo)) {
                continue;
            }
            let before = photo.snapshot(label);
            if photo.params.color_profile != params.color_profile {
                photo.reference = None;
                photo.reference_name.clear();
            }
            photo.history.push(before);
            photo.params.clone_from(params);
            if let Some(filter)=filter{filter.apply(photo);}
            if crop_changed {
                photo.crop = crop;
                photo.mark_crop_dirty();
            } else {
                photo.mark_recipe_dirty();
            }
            pasted += 1;
        }
        if pasted > 0 {
            self.mark_autosave_dirty();
        }
        pasted
    }

    fn virtual_copy(&mut self,index:usize){
        let id=self.alloc_photo_id();
        let Some(p)=self.photos.get(index)else{return};
        if p.raw_pending(){self.note("请等显影完成后再创建副本".into());return;}
        let Some(variant)=self.photos.iter().filter(|v|v.path==p.path).map(|v|v.variant).max().unwrap_or(0).checked_add(1)
            else{self.note("副本数量已达上限".into());return;};
        let mut copy=Photo::from_preview(id,p.path.clone(),p.is_raw,p.source_dims,p.thumbnail.clone(),p.base.clone());
        copy.apply_snapshot(p.snapshot("虚拟副本"));
        copy.developed=p.developed.clone();
        copy.mem_source=p.mem_source.clone();
        copy.variant=variant;
        copy.rating=p.rating;
        copy.color_tag=p.color_tag;
        copy.framepick=p.framepick.clone();
        copy.capture=p.capture.clone();
        let prev=self.current;
        self.photos.push(copy);
        self.switch_to(self.photos.len()-1,Some(prev));
        self.reveal_current_thumb=true;
        self.mark_autosave_dirty();
        self.status=format!("已创建虚拟副本 V{variant} · 原片未复制");
    }

    fn remove_photo(&mut self, id: PhotoId) {
        let Some(index) = self.photos.iter().position(|p| p.id == id) else { return };
        let path = self.photos[index].path.clone();
        let was_current = index == self.current;
        self.photos.remove(index);
        self.source_cache.remove(&path);
        self.thumb_pool.remove(id);
        self.selected.remove(&id);
        self.export_marks.remove(&id);
        if self.photos.is_empty() {
            self.current = 0;
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
            self.status = "已移除全部照片".into();
            return;
        }
        if was_current {
            let prev = self.current;
            let next = index.min(self.photos.len() - 1);
            self.switch_to(next, Some(prev));
        } else if self.current != NO_CURRENT_PHOTO && index < self.current {
            self.current -= 1;
        }
        self.reconcile_current_with_filter();
        self.status = "已移除照片".into();
    }

    pub(crate) fn switch_to(&mut self, next: usize, prev: Option<usize>) {
        if prev!=Some(next){self.auto_sync=None;self.sync_slider_draft=None;}
        self.current = next;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.on_active_photo_changed(prev);
    }

    pub(crate) fn step_photo(&mut self, delta: isize) {
        let vis = self.visible_indices();
        if vis.len() < 2 {
            return;
        }
        let pos = vis.iter().position(|&i| i == self.current).unwrap_or(0);
        let next_pos = (pos as isize + delta).rem_euclid(vis.len() as isize) as usize;
        let next_idx = vis[next_pos];
        if next_idx != self.current {
            let prev = (self.current < self.photos.len()).then_some(self.current);
            self.switch_to(next_idx, prev);
            self.reveal_current_thumb = true;
        }
    }

    fn export_marks_poll(&mut self) {
        use crate::export::ExportMark;
        for (id, mark) in self.exporter.take_marks() {
            if let Some(badge) = self.export_marks.get_mut(&PhotoId(id)) {
                *badge = match mark {
                    ExportMark::Running => 1,
                    ExportMark::Succeeded => 2,
                    ExportMark::Failed => 3,
                    ExportMark::Cancelled => 0,
                };
            }
        }
    }

    pub fn mark_autosave_dirty(&mut self) {
        self.autosave_dirty_at = Some(std::time::Instant::now());
    }

    fn autosave_tick(&mut self) {
        if self.closing || self.quit_after_export {
            return;
        }
        let Some(dirty) = self.autosave_dirty_at else { return };
        if dirty.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.flush_autosave();
    }

    fn flush_autosave(&mut self) {
        if self.autosave_dirty_at.take().is_none() || self.quit_after_export
            || self.auto_screenshot.is_some() || self.auto_export.is_some() {
            return;
        }
        let Some(path) = self.autosave_path.clone() else { return };
        // Merely opening a photo must not overwrite its unaccepted recovery
        // entry when another photo triggers an autosave. Match duplicates in order.
        let offered = self.autosave_offer.as_ref().map(|s| s.photos.as_slice()).unwrap_or_default();
        let mut pending: HashMap<(&Path,u32), VecDeque<usize>> = HashMap::new();
        for (i, saved) in offered.iter().enumerate() {
            pending.entry((&saved.path,saved.variant)).or_default().push_back(i);
        }
        let mut matched = vec![false; offered.len()];
        let mut session = crate::autosave::Session::default();
        for p in &self.photos {
            if let Some(i) = pending.get_mut(&(p.path.as_path(),p.variant)).and_then(VecDeque::pop_front) {
                matched[i] = true;
                if !p.history.can_undo() && !p.history.can_redo() && p.history.versions.is_empty() && !p.is_edited() && p.rating == 0 && p.color_tag.is_none() {
                    let mut pending_entry=offered[i].clone();
                    if p.framepick.is_some(){pending_entry.framepick=p.framepick.clone();}
                    session.photos.push(pending_entry);
                    continue;
                }
            }
            session.photos.push(crate::autosave::SessionPhoto {
                path: p.path.clone(),
                raw:p.raw.clone(),
                params: p.params_for_save(),
                edit_versions: p.history.versions.clone(),
                crop: p.crop,
                liquify: p.liquify.clone(),
                anchors: p.anchors,
                cube_name: p.cube_path.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
                rating: p.rating,
                color_tag: p.color_tag.map(|t| t.key().to_string()),
                framepick: p.framepick.clone(),
                variant:p.variant,
                metadata:p.metadata.clone(),
            });
        }
        session.photos.extend(self.restoring.iter().cloned());
        session.photos.extend(offered.iter().zip(matched).filter_map(|(s, used)| (!used).then(|| s.clone())));
        if let Err(reason) = crate::autosave::save(&path, &session) {
            self.note(format!("自动暂存失败：{reason}"));
        }
    }

    fn restore_autosave(&mut self) {
        let Some(session) = self.autosave_offer.take() else { return };
        let mut restored = 0usize;
        let mut paths = Vec::new();
        let mut open: HashMap<(PathBuf,u32), VecDeque<usize>> = HashMap::new();
        for (idx, p) in self.photos.iter().enumerate() {
            open.entry((p.path.clone(),p.variant)).or_default().push_back(idx);
        }
        for saved in session.photos {
            if let Some(idx) = open.get_mut(&(saved.path.clone(),saved.variant)).and_then(VecDeque::pop_front) {
                restored += usize::from(self.restore_recipe(idx, saved));
            } else {
                paths.push(saved.path.clone());
                self.restoring.push_back(saved);
            }
        }
        self.reconcile_current_with_filter();
        if self.autosave_offer.is_none() {
            self.status = format!("已恢复 {restored} 张，等待载入 {} 张", paths.len());
        }
        if !paths.is_empty() {
            self.loader.submit(paths);
        }
    }

    fn take_restore(&mut self, path: &Path) -> Option<crate::autosave::SessionPhoto> {
        let index = self.restoring.iter().position(|p| p.path == path)?;
        self.restoring.remove(index)
    }

    fn restore_recipe(&mut self, idx: usize, saved: crate::autosave::SessionPhoto) -> bool {
        let path = (!saved.cube_name.is_empty()).then(|| {
            self.catalog.luts.iter().find(|l| l.name == saved.cube_name)
                .map(|l| l.path.clone()).unwrap_or_else(|| PathBuf::from(&saved.cube_name))
        });
        let cube = match path.as_deref().map(CubeLut::load).transpose() {
            Ok(cube) => cube.map(Arc::new),
            Err(reason) => {
                self.autosave_offer.get_or_insert_with(Default::default).photos.push(saved);
                self.note(format!("未恢复该照片，请检查滤镜文件：{reason}"));
                return false;
            }
        };
        let label = self.cube_label(path.as_deref());
        let photo = &mut self.photos[idx];
        let mut before = photo.snapshot("恢复暂存");
        before.curation = Some((photo.rating, photo.color_tag));
        photo.history.push(before);
        photo.raw=saved.raw.for_source(photo.is_raw);
        photo.params = saved.params;
        photo.history.versions = saved.edit_versions;
        photo.history.pending_delete = None;
        photo.reference = None;
        photo.reference_name.clear();
        photo.crop = photo.crop_for_source(saved.crop);
        photo.liquify = saved.liquify;
        photo.cube = cube;
        photo.cube_name = label;
        photo.cube_path = path;
        photo.rating = saved.rating.min(5);
        photo.color_tag = saved.color_tag.as_deref().and_then(ColorTag::from_key);
        photo.variant=saved.variant;
        photo.metadata=saved.metadata;
        if photo.framepick.is_none() { photo.framepick = saved.framepick; }
        photo.mark_crop_dirty();
        photo.anchors = saved.anchors;
        if idx == self.current && self.crop_overlay {
            self.crop_before_edit = Some(photo.crop);
        }
        true
    }

    fn ignore_autosave(&mut self) {
        self.autosave_offer = None;
        self.status = "已忽略上次自动暂存".into();
        // Ignoring a failed entry must not remove the recipes still being decoded.
        if !self.restoring.is_empty() {
            self.mark_autosave_dirty();
            self.flush_autosave();
            return;
        }
        if self.photos.iter().any(|p| p.is_edited() || p.rating != 0 || p.color_tag.is_some() || p.framepick.is_some()) {
            self.mark_autosave_dirty();
        }
        if let Some(path) = self.autosave_path.clone() {
            if let Err(e) = std::fs::remove_file(path) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    self.note(format!("无法移除上次自动暂存：{e}"));
                }
            }
        }
    }

    fn export_poll(&mut self, ctx: &egui::Context) {
        if !self.closing_after_auto_export {
            return;
        }
        if self.exporter.is_active() {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let p = self.exporter.progress();
        let result = if p.succeeded == 1 && p.failed == 0 && !p.cancelled {
            Ok(())
        } else {
            Err(p.failures.first().map(|(_, reason)| reason.clone()).unwrap_or_else(|| "自动导出已取消".into()))
        };
        let _ = self.auto_export_result.set(result);
        self.note(format!(
            "自动导出完成：成功 {}，失败 {}，共 {} 张",
            p.succeeded, p.failed, p.total
        ));
        self.closing_after_auto_export = false;
        self.auto_export = None;
        if self.auto_screenshot.is_some() {
            // The export can finish before the first visible preview frame.
            // Resume the preview worker and wait for the framebuffer as well.
            ctx.request_repaint();
            return;
        }
        self.closing = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn anchor_poll(&mut self) {
        let Some((id, rx)) = self.anchor_task.take() else { return };
        match rx.try_recv() {
            Ok(result) => {
                if let Some(photo) = self.photos.iter_mut().find(|p| p.detection_key() == id) {
                    match result {
                        Ok(anchors) => {
                            photo.anchors = Some(anchors);
                            photo.active_face_idx = photo.detected_faces.iter().position(|f| f.anchors == anchors);
                            photo.mark_recipe_dirty();
                            self.status = "锚点已自动检测".into();
                        }
                        Err(reason) => self.status = reason,
                    }
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => self.anchor_task = Some((id, rx)),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
        }
    }

    fn face_poll(&mut self) {
        let Some((id, rx)) = self.face_task.take() else { return };
        match rx.try_recv() {
            Ok(answer) => {
                self.face_cache.insert(id, answer);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => self.face_task = Some((id, rx)),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
        }
    }

    pub(crate) fn export_dialog(&mut self) {
        self.export_dialog_size(false);
    }

    pub(crate) fn export_dialog_size(&mut self, original: bool) {
        let size = match self.current_export_size(original) {
            Ok(size) => size,
            Err(reason) => { self.note(reason); self.show_settings_window = true; return; }
        };
        let name = self
            .photo()
            .and_then(|p| p.path.file_stem().map(|s| format!("{}{}-光屿.{}", s.to_string_lossy(),p.variant_suffix(), self.format.extension())))
            .unwrap_or_else(|| format!("导出.{}", self.format.extension()));
        let filters: &[(&str, &[&str])] = &[("JPEG", &["jpg"]), ("PNG", &["png"]), ("TIFF", &["tif", "tiff"]), ("PSD", &["psd"])];
        let mut dialog = rfd::FileDialog::new().set_file_name(&name)
            .set_title(format!("导出图片 · {}×{} 像素", size.output.0, size.output.1));
        for &(label, ext) in filters.iter().filter(|(_,ext)|ext.contains(&self.format.extension()))
            .chain(filters.iter().filter(|(_,ext)|!ext.contains(&self.format.extension()))) {
            dialog = dialog.add_filter(label, ext);
        }
        if let Some(path) = dialog.save_file() {
            if original { self.export_one(&path, true); } else { self.export_to(&path); }
        }
    }

    pub(crate) fn packs_panel(&mut self, ui: &mut egui::Ui) {
        enum Act {
            Preset(lumacore::presets::Preset),
            Recipe(lumacore::pack::CatalogRecipe),
            Lut(lumacore::pack::CatalogLut),
            Skill(String),
            Texture(String, u32),
        }
        let enabled = self.catalog.packs.iter().filter(|p| p.enabled).count();
        let mut toggle: Option<(String, bool)> = None;
        let mut problems: Vec<String> = Vec::new();
        egui::CollapsingHeader::new(format!("已安装扩展包（{enabled} 个启用）"))
            .id_salt("packs-panel")
            .default_open(true)
            .show(ui, |ui| {
                if self.catalog.packs.is_empty() {
                    ui.weak(r"将扩展包放入 %APPDATA%\lumaisle\packs，或运行 `LumaIsle packs install <文件>`。");
                    return;
                }
                let mut act: Option<Act> = None;
                for pack in &self.catalog.packs {
                    let mut on = pack.enabled;
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut on, "").on_hover_text("关闭后该包内技能/预设/滤镜/配方将不生效").changed() {
                            toggle = Some((pack.id.clone(), on));
                        }
                        let title = if pack.version.is_empty() {
                            pack.name.clone()
                        } else {
                            format!("{}  {}", pack.name, pack.version)
                        };
                        ui.label(egui::RichText::new(title).strong());
                        if !pack.enabled {
                            ui.weak("已关闭");
                        }
                    });
                    if !pack.enabled {
                        continue;
                    }
                    if !pack.presets.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            for preset in &pack.presets {
                                if ui.small_button(&preset.name).clicked() {
                                    act = Some(Act::Preset(preset.clone()));
                                }
                            }
                        });
                    }
                    for recipe in self.catalog.recipes.iter().filter(|r| r.pack == pack.id) {
                        if ui.small_button(format!("配方：{}", recipe.name)).on_hover_text(&recipe.description).clicked() {
                            act = Some(Act::Recipe(recipe.clone()));
                        }
                    }
                    for lut in self.catalog.luts.iter().filter(|l| l.pack == pack.id) {
                        if ui.small_button(format!("滤镜：{}", lut.name)).clicked() {
                            act = Some(Act::Lut(lut.clone()));
                        }
                    }
                    if !pack.skills.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            for skill in &pack.skills {
                                if ui.small_button(format!("技能：{}", skill.title)).on_hover_text(&skill.description).clicked() {
                                    act = Some(Act::Skill(skill.id.clone()));
                                }
                            }
                        });
                    }
                    for texture in &pack.textures {
                        if ui.small_button(format!("贴图：{} {}", texture.kind, texture.index)).clicked() {
                            act = Some(Act::Texture(texture.kind.clone(), texture.index));
                        }
                    }
                    ui.separator();
                }
                for problem in self.catalog.problems.iter().chain(self.catalog.conflicts.iter()) {
                    problems.push(problem.clone());
                }
                match act {
                    Some(Act::Preset(preset)) => {
                        if let Some(photo) = self.photo_mut() {
                            let before = photo.snapshot(&preset.name);
                            match photo.params.apply_preset(&preset) {
                                Ok(()) => {
                                    photo.history.push(before);
                                    photo.mark_recipe_dirty();
                                    self.status = format!("已套用扩展包预设 {}", preset.name);
                                }
                                Err(reason) => self.status = format!("预设失败：{reason}"),
                            }
                        }
                    }
                    Some(Act::Recipe(recipe)) => {
                        let face = self.face_present();
                        let applied = match self.photo_mut() {
                            Some(photo) => {
                                let context = lumacore::pack::RecipeContext { face, width: photo.base.w, height: photo.base.h };
                                let before = photo.snapshot(&recipe.name);
                                match lumacore::pack::apply_recipe_in(&mut photo.params, &recipe, &context) {
                                    Ok(changes) => {
                                        photo.history.push(before);
                                        photo.mark_recipe_dirty();
                                        Some(format!("已套用配方 {}（{} 处改动）", recipe.name, changes.len()))
                                    }
                                    Err(reason) => Some(format!("配方失败：{reason}")),
                                }
                            }
                            None => None,
                        };
                        if let Some(line) = applied {
                            self.status = line;
                        }
                    }
                    Some(Act::Lut(lut)) => match lumacore::cube::CubeLut::load(&lut.path) {
                        Ok(table) => {
                            let name = lut.name.clone();
                            let intensity = lut.intensity;
                            self.edit_current(&name, false, |photo| {
                                photo.cube = Some(Arc::new(table));
                                photo.cube_path = Some(lut.path.clone());
                                photo.cube_name = name.clone();
                                photo.params.cube_intensity = intensity;
                            });
                            self.status = format!("已套用滤镜 {}", lut.name);
                        }
                        Err(reason) => self.status = format!("滤镜 {}：{reason}", lut.name),
                    },
                    Some(Act::Skill(id)) => {
                        self.ai_skill = id.clone();
                        self.status = format!("AI 技能已切换为 {id}");
                    }
                    Some(Act::Texture(kind, index)) => {
                        let label = format!("{kind}_choice");
                        let degree = format!("{kind}_degree");
                        self.select_makeup_option(&label, &degree, &kind, (index as f32) * 10.0);
                    }
                    None => {}
                }
            });
        if let Some((id, on)) = toggle {
            let mut state = lumacore::pack::load_state();
            state.off.retain(|x| x != &id);
            if !on {
                state.off.push(id.clone());
            }
            match lumacore::pack::save_state(&state) {
                Ok(()) => {
                    self.catalog = lumacore::pack::load();
                    self.preset_thumbs_worker.cancel();
                    self.preset_thumbs_pending.clear();
                    self.preset_thumbs.clear();
                    self.preset_thumbs_luts_for = None;
                    self.preset_thumbs_for = None;
                    let _ = lumacore::pack::sync_textures(&self.catalog);
                    if self.catalog.skill(&self.ai_skill).is_none() {
                        self.ai_skill = lumacore::ai::DEFAULT_SKILL.to_string();
                    }
                    self.status = format!("扩展包 {id} 已{}", if on { "启用" } else { "关闭" });
                }
                Err(reason) => self.status = format!("写 packs.json 失败：{reason}"),
            }
        }
        for problem in problems {
            ui.colored_label(theme::STATUS_WARN, problem);
        }
    }

    fn face_present(&mut self) -> Option<bool> {
        let id = self.photo()?.id;
        if let Some(cached) = self.face_cache.get(&id) {
            return *cached;
        }
        if self.face_task.as_ref().map(|(t, _)| *t == id).unwrap_or(false) {
            return None;
        }
        #[cfg(feature = "ort")]
        {
            let model = lumacore::face::default_model()?;
            let base = Arc::clone(&self.photo()?.base);
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let answer = lumacore::face::detect_face(&base, &model).ok().flatten().map(|_| true);
                let _ = tx.send(answer);
            });
            self.face_task = Some((id, rx));
        }
        None
    }

    // -----------------------------------------------------------------------
    // Filmstrip Dock (Row 1: Import/Filter/Rating/ColorTag/Compare/Select; Row 2: Cards + Context Menu)
    // -----------------------------------------------------------------------

    fn filmstrip_curation_controls(&mut self, ui: &mut egui::Ui, show_name: bool) {
        let Some(photo) = self.photo() else { return };
        let fname = photo
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let dims = photo.source_dims;
        let cur_rating = photo.rating;
        let pal = theme::palette(self.theme_mode);
        let cur_tag = photo.color_tag;
        let cur_idx = self.current;

        if show_name {
            let name_width = (ui.available_width() - 402.0).clamp(54.0, 168.0);
            let label = format!("{fname}  ·  {} × {}", dims.0, dims.1);
            ui.add_sized(
                [name_width, 18.0],
                egui::Label::new(egui::RichText::new(&label).size(11.5).color(pal.text_secondary)).truncate(),
            ).on_hover_text(label);
            ui.separator();
        }

        // 5 Color Tag Dots
        let mut clicked_tag = None;
        for tag in ColorTag::ALL {
            let active = cur_tag == Some(tag);
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
            ui.painter().circle_filled(rect.center(), if active { 5.8 } else { 4.8 }, tag.color());
            if active {
                ui.painter().circle_stroke(rect.center(), 7.0, Stroke::new(1.4_f32, pal.text_primary));
            } else if resp.hovered() {
                ui.painter().circle_stroke(rect.center(), 6.5, Stroke::new(1.0_f32, pal.text_secondary));
            }
            if resp.on_hover_text(tag.label()).clicked() {
                clicked_tag = Some(tag);
            }
        }
        if let Some(tag) = clicked_tag {
            self.toggle_photo_color_tag(cur_idx, tag);
        }

        ui.add_space(4.0);
        // 5 Rating Stars
        let mut clicked_star = None;
        for s in 1..=5u8 {
            let lit = s <= cur_rating;
            let col = if lit {
                Color32::from_rgb(245, 194, 68)
            } else {
                pal.text_muted
            };
            let resp = ui
                .add(
                    egui::Label::new(egui::RichText::new(if lit { "★" } else { "☆" }).size(14.0).color(col))
                        .sense(Sense::click()),
                )
                .on_hover_text(format!("{s} 星（再次点击清除）"));
            if resp.clicked() {
                clicked_star = Some(s);
            }
        }
        if let Some(s) = clicked_star {
            self.toggle_photo_rating(cur_idx, s);
        }
    }

    fn filmstrip_size_controls(&mut self, ui: &mut egui::Ui) {
        let pal = theme::current(ui.ctx());
        let (outer, _) = ui.allocate_exact_size(Vec2::new(82.0, theme::CONTROL_H), Sense::hover());
        ui.painter().rect_filled(outer, theme::RADIUS, pal.glass_well_bg);
        let inner = outer.shrink(2.0);
        for (i, sz) in [FilmThumbSize::Small, FilmThumbSize::Medium, FilmThumbSize::Large].into_iter().enumerate() {
            let pos = inner.min + Vec2::new(i as f32 * 26.0, 0.0);
            let cell = Rect::from_min_size(pos, Vec2::new(26.0, inner.height()));
            let response = ui.interact(cell, ui.id().with(("thumbnail-size", i)), Sense::click());
            let active = self.film_thumb_size == sz;
            if active || response.hovered() || response.has_focus() {
                ui.painter().rect_filled(cell, theme::INNER_RADIUS,
                    if active { pal.glass_active_pill } else { pal.glass_card_hover });
            }
            ui.painter().text(cell.center(), egui::Align2::CENTER_CENTER, sz.short_label(),
                egui::FontId::proportional(11.0), if active { pal.text_primary } else { pal.text_muted });
            if response.on_hover_text(format!("缩略图尺寸：{}", sz.short_label())).clicked() {
                self.film_thumb_size = sz;
            }
        }
    }

    pub(crate) fn thumbnail_texture(ctx: &egui::Context, pool: &mut ThumbPool, photo: &Photo) -> Option<egui::TextureHandle> {
        pool.get(photo.id).or_else(|| {
            let image = if pool.display.is_some() {
                let small=photo.base.fit_within(crate::loader::THUMB_EDGE);
                crate::monitor::frame(&small,photo.developed.working_space,&pool.display).ok()?.into_color_image()
            } else {photo.thumbnail.as_ref()?.clone().into_color_image()};
            let handle = ctx.load_texture(format!("thumb-{}", photo.id.0), image, egui::TextureOptions::LINEAR);
            pool.insert(photo.id, handle.clone());
            Some(handle)
        })
    }

    fn filmstrip_dock(&mut self, ui: &mut egui::Ui) {
        let pal = theme::palette(self.theme_mode);
        let vis = self.visible_indices();
        let hidden_sel = self.hidden_selected_count();
        let narrow = ui.available_width() < 640.0;
        let compact = ui.available_width() < 510.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = theme::CONTROL_H;
            ui.spacing_mut().button_padding.x = 6.0;
            if compact {
                ui.spacing_mut().item_spacing.x = 3.0;
            }
            if ui
                .add(egui::Button::new(egui::RichText::new(if compact { "导入" } else { "导入图片" })
                    .color(pal.text_primary)).min_size(Vec2::new(if compact { 44.0 } else { 76.0 }, theme::CONTROL_H)))
                .on_hover_text("导入一张或多张图片 (Ctrl+O)")
                .clicked()
            {
                self.open_dialog();
            }

            // Filter dropdown (全部 / 未评分 / 1-5★ / 无色标 / 5 color tags)
            let mut next_filter = self.film_filter;
            egui::ComboBox::from_id_salt("filmstrip-filter")
                .selected_text(if self.library.active.active(){"组合筛选".to_string()}else{self.film_filter.label()})
                .width(86.0)
                .show_ui(ui, |ui| {
                    if ui.selectable_value(&mut next_filter, FilmFilter::All, "全部图片").clicked() {
                        self.library.active=Default::default();
                        self.reconcile_current_with_filter();
                    }
                    if ui.button("组合筛选与智能收藏…").clicked(){
                        self.library.draft=self.library.active.clone();
                        self.lab.from_panel(Some("智能收藏"));
                        ui.close_menu();
                    }
                    ui.separator();
                    ui.selectable_value(&mut next_filter, FilmFilter::Unrated, "未评分");
                    for s in 1..=5u8 {
                        ui.selectable_value(&mut next_filter, FilmFilter::Stars(s), format!("{s} 星"));
                    }
                    ui.separator();
                    ui.selectable_value(&mut next_filter, FilmFilter::Untagged, "无色标");
                    for tag in ColorTag::ALL {
                        ui.selectable_value(&mut next_filter, FilmFilter::Color(tag), tag.label());
                    }
                });
            if next_filter != self.film_filter {
                self.set_film_filter(next_filter);
            }

            if ui.add_enabled(!vis.is_empty() && self.loading.1 == 0,
                egui::Button::new("挑片").min_size(Vec2::new(46.0, theme::CONTROL_H)))
                .on_hover_text("本地辅助挑片 · 检查睁眼、微笑、清晰度和亮度，比较相似照片")
                .on_disabled_hover_text("请等待导入完成，并确保当前筛选下有照片")
                .clicked()
            {
                self.culling = Some(crate::culling::Review::new(&self.photos, &vis));
            }

            // Sort dropdown (stays on Row 1 when wide; moves cleanly to Row 2 on narrow viewports)
            if !narrow {
                egui::ComboBox::from_id_salt("filmstrip-sort")
                    .selected_text(self.film_sort.label())
                    .width(88.0)
                    .show_ui(ui, |ui| {
                        for s in [
                            FilmSort::ImportOrder,
                            FilmSort::NameAsc,
                            FilmSort::RatingDesc,
                            FilmSort::EditedFirst,
                        ] {
                            ui.selectable_value(&mut self.film_sort, s, s.label());
                        }
                    });
                self.filmstrip_size_controls(ui);
            }

            // Inline animated import progress bar when loading batch photos
            if self.loading.1 > 0 && ui.available_width() >= 540.0 {
                let frac = (self.loading.0 as f32 / self.loading.1.max(1) as f32).clamp(0.0, 1.0);
                ui.add(
                    egui::ProgressBar::new(frac)
                        .desired_width(104.0)
                        .animate(true)
                        .text(format!("导入 {}/{}", self.loading.0, self.loading.1)),
                );
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let cmp_btn = ui
                    .add_enabled(
                        self.photo().is_some(),
                        egui::Button::new(if compact { "对比" } else { "按住对比" })
                            .min_size(Vec2::new(if compact { 44.0 } else { 68.0 }, theme::CONTROL_H)),
                    )
                    .on_hover_text("按住预览原图，松开恢复精修（或按住空格键）");
                self.compare_held = cmp_btn.is_pointer_button_down_on();

                if ui
                    .add_enabled(!self.selected.is_empty(), egui::Button::new("取消全选").frame(false).min_size(Vec2::new(60.0, theme::CONTROL_H)))
                    .clicked()
                {
                    self.selected.clear();
                }
                if ui
                    .add_enabled(!vis.is_empty(), egui::Button::new("全选").frame(false).min_size(Vec2::new(36.0, theme::CONTROL_H)))
                    .on_hover_text("全选当前筛选可见的图片（Ctrl+A）")
                    .clicked()
                {
                    self.select_all_visible();
                }
                let count = if hidden_sel > 0 {
                    format!("含 {hidden_sel} 张隐藏")
                } else if narrow || ui.available_width() < 84.0 {
                    format!("{} / {}", self.selected.len(), vis.len())
                } else {
                    format!("已选 {} / {} 张", self.selected.len(), vis.len())
                };
                let color = if hidden_sel > 0 { pal.status_warn } else { pal.text_muted };
                let summary = format!("共 {} 张，当前可见 {} 张，已选 {} 张，其中隐藏 {hidden_sel} 张",
                    self.photos.len(), vis.len(), self.selected.len());
                ui.add(egui::Label::new(egui::RichText::new(count).size(11.0).color(color)).truncate())
                    .on_hover_text(summary);
            });
        });

        if narrow {
            let row = Vec2::new(ui.available_width(), theme::CONTROL_H);
            ui.allocate_ui_with_layout(row, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.spacing_mut().interact_size.y = theme::CONTROL_H;
                self.filmstrip_curation_controls(ui, !compact);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.filmstrip_size_controls(ui);
                    egui::ComboBox::from_id_salt("filmstrip-sort")
                        .selected_text(self.film_sort.label())
                        .width(86.0)
                        .show_ui(ui, |ui| {
                            for s in [
                                FilmSort::ImportOrder,
                                FilmSort::NameAsc,
                                FilmSort::RatingDesc,
                                FilmSort::EditedFirst,
                            ] {
                                ui.selectable_value(&mut self.film_sort, s, s.label());
                            }
                        });
                });
            });
        }

        // Row 2: Horizontal thumbnail cards + legacy Right-Click Context Menu
        if vis.is_empty() {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("当前筛选条件下没有匹配图片")
                        .size(11.5)
                        .color(pal.status_warn),
                );
                if ui.small_button("显示全部").clicked() {
                    self.library.active=Default::default();
                    self.set_film_filter(FilmFilter::All);
                }
            });
            return;
        }

        enum CtxAct {
            Copy(usize),
            PasteOne(PhotoId),
            PasteSelected,
            SyncFrom(usize, u8),
            SyncFramepick(usize),
            VirtualCopy(usize),
            MatchSeries(usize),
            DeliverSeries(usize),
            SetRating(Vec<usize>, u8),
            SetColor(Vec<usize>, Option<ColorTag>),
            ExportOne(usize),
            RemoveOne(PhotoId),
            RemoveSelected,
            ClearSelection,
        }

        let modifiers = ui.input(|i| i.modifiers);
        let mut clicked: Option<(usize, usize, bool, bool)> = None;
        let mut ctx_act: Option<CtxAct> = None;
        let has_clipboard = self.clipboard.is_some();

        egui::ScrollArea::horizontal()
            .id_salt("filmstrip-scroll")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (card_w, card_h) = self.film_thumb_size.card_dims();
                    for (vis_pos, &index) in vis.iter().enumerate() {
                        // Keep off-screen slots without repeatedly evicting visible GPU textures.
                        let left = ui.cursor().left();
                        if self.reveal_current_thumb && self.current == index {
                            let slot = Rect::from_min_size(ui.cursor().min, Vec2::new(card_w, card_h));
                            ui.scroll_to_rect(slot, None);
                            self.reveal_current_thumb = false;
                        }
                        if left + card_w < ui.clip_rect().left() || left > ui.clip_rect().right() {
                            ui.allocate_space(Vec2::new(card_w, card_h));
                            continue;
                        }
                        let p = &self.photos[index];
                        let id = p.id;
                        let mut name = p.path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                        if p.variant!=0 {name=format!("V{} · {name}",p.variant);}
                        let (photo_w, photo_h) = p.source_dims;
                        let is_current = self.current == index;
                        let is_selected = self.selected.contains(&id);
                        let edited = p.is_edited();
                        let is_raw = p.is_raw;
                        let rating = p.rating;
                        let color_tag = p.color_tag;
                        let framepick = p.framepick.as_ref();
                        let mark = self.export_marks.get(&id).copied().unwrap_or(0);
                        let multi_ctx = self.selected.len() > 1 && is_selected;

                        let texture = Self::thumbnail_texture(ui.ctx(), &mut self.thumb_pool, p);
                        ui.vertical(|ui| {
                            ui.set_width(card_w);
                            let (rect, response) = ui.allocate_exact_size(Vec2::new(card_w, card_h), Sense::click());
                            let painter = ui.painter();
                            painter.rect_filled(rect, theme::RADIUS, pal.glass_well_bg);

                            if let Some(tex) = &texture {
                                let bounds = rect.shrink(2.0);
                                let src = tex.size_vec2();
                                let size = src * (bounds.width() / src.x).min(bounds.height() / src.y);
                                egui::Image::from_texture((tex.id(), size))
                                    .corner_radius(theme::INNER_RADIUS)
                                    .paint_at(ui, Rect::from_center_size(bounds.center(), size));
                            }

                            // Top-left index pill
                            let idx_rect = Rect::from_min_size(rect.left_top() + Vec2::new(3.0, 3.0), Vec2::new(20.0, 14.0));
                            painter.rect_filled(idx_rect, theme::INNER_RADIUS, Color32::from_black_alpha(165));
                            painter.text(
                                idx_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                format!("{}", index + 1),
                                egui::FontId::proportional(9.5),
                                Color32::from_gray(230),
                            );

                            // Top-right status badges (edited / RAW / export mark)
                            let mut rx = rect.right() - 4.0;
                            if mark > 0 {
                                let (txt, col) = match mark {
                                    1 => ("…", theme::ACCENT_HOVER),
                                    2 => ("✓", theme::STATUS_OK),
                                    _ => ("✗", theme::STATUS_ERR),
                                };
                                painter.text(
                                    Pos2::new(rx, rect.top() + 9.0),
                                    egui::Align2::RIGHT_CENTER,
                                    txt,
                                    egui::FontId::proportional(11.0),
                                    col,
                                );
                                rx -= 13.0;
                            }
                            if edited {
                                painter.circle_filled(Pos2::new(rx - 3.0, rect.top() + 9.0), 3.2, theme::STATUS_OK);
                                rx -= 10.0;
                            }
                            if is_raw {
                                painter.text(
                                    Pos2::new(rx, rect.top() + 9.0),
                                    egui::Align2::RIGHT_CENTER,
                                    "RAW",
                                    egui::FontId::proportional(8.5),
                                    theme::BADGE_BETA_FG,
                                );
                            }
                            if let Some(meta) = &framepick {
                                let label = if meta.group > 0 {
                                    if meta.best { format!("G{}★", meta.group) } else { format!("G{}", meta.group) }
                                } else if meta.best { "★".to_string() } else { String::new() };
                                if !label.is_empty() {
                                    painter.text(
                                        Pos2::new(rect.left() + 5.0, rect.top() + 24.0),
                                        egui::Align2::LEFT_CENTER,
                                        label,
                                        egui::FontId::proportional(9.0),
                                        theme::ACCENT_HOVER,
                                    );
                                }
                            }

                            // Bottom overlay strip (color dot + stars)
                            if color_tag.is_some() || rating > 0 {
                                let bar = Rect::from_min_max(
                                    Pos2::new(rect.left() + 1.5, rect.bottom() - 15.0),
                                    Pos2::new(rect.right() - 1.5, rect.bottom() - 1.5),
                                );
                                painter.rect_filled(bar, theme::INNER_RADIUS, Color32::from_black_alpha(165));
                                if let Some(tag) = color_tag {
                                    painter.circle_filled(Pos2::new(bar.left() + 7.0, bar.center().y), 3.8, tag.color());
                                }
                                if rating > 0 {
                                    painter.text(
                                        Pos2::new(bar.right() - 3.0, bar.center().y),
                                        egui::Align2::RIGHT_CENTER,
                                        "★".repeat(rating as usize),
                                        egui::FontId::proportional(9.5),
                                        Color32::from_rgb(245, 194, 68),
                                    );
                                }
                            }

                            // Selection / active borders
                            let border = if is_current {
                                Stroke::new(2.0_f32, pal.accent_border)
                            } else if is_selected {
                                Stroke::new(2.0_f32, Color32::from_rgb(245, 194, 68))
                            } else if response.hovered() {
                                Stroke::new(1.2_f32, pal.glass_border_strong)
                            } else {
                                Stroke::new(1.0_f32, pal.glass_border)
                            };
                            painter.rect_stroke(rect, theme::RADIUS, border, egui::StrokeKind::Inside);

                            if response.clicked() {
                                clicked = Some((index, vis_pos, modifiers.ctrl, modifiers.shift));
                            }

                            // legacy Right-click Context Menu
                            if let Some(meta)=framepick {
                                response.clone().on_hover_ui(|ui|{ui.set_max_width(320.);ui.label(meta.detail());});
                            }
                            response.context_menu(|ui| {
                                if ui.button("摄影工具…").clicked(){self.lab.open=true;ui.close_menu();}
                                if ui.button("创建虚拟副本").clicked(){
                                    ctx_act=Some(CtxAct::VirtualCopy(index));ui.close_menu();
                                }
                                if ui.add_enabled(self.photos.len()>1,egui::Button::new("组照匹配 · 以此图为标准…")).clicked(){
                                    ctx_act=Some(CtxAct::MatchSeries(index));ui.close_menu();
                                }
                                if ui.button("组照交付 · 复核异常片…").clicked(){
                                    ctx_act=Some(CtxAct::DeliverSeries(index));ui.close_menu();
                                }
                                ui.separator();
                                if let Some(meta) = framepick {
                                    ui.set_max_width(308.);
                                    ui.label(egui::RichText::new(meta.detail()).size(11.5).color(pal.text_secondary));
                                    if meta.group > 0 && ui.add_enabled(self.pending_manifests==0,egui::Button::new("将此图调色同步到拾帧同组"))
                                        .on_hover_text("仅同步白平衡、基础调色、曲线、HSL、颜色分级和校准。保留裁切、图层与个人精修。").clicked() {
                                        ctx_act = Some(CtxAct::SyncFramepick(index));
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                }
                                if multi_ctx {
                                    let n = self.selected.len();
                                    ui.label(egui::RichText::new(format!("已选中 {n} 张照片")).strong().size(11.5));
                                    ui.separator();
                                    if ui.add_enabled(has_clipboard, egui::Button::new(format!("粘贴参数（{n} 张）"))).clicked() {
                                        ctx_act = Some(CtxAct::PasteSelected);
                                        ui.close_menu();
                                    }
                                    ui.menu_button("批量评分", |ui| {
                                        let idxs: Vec<usize> = self
                                            .photos
                                            .iter()
                                            .enumerate()
                                            .filter(|(_, x)| self.selected.contains(&x.id))
                                            .map(|(i, _)| i)
                                            .collect();
                                        if ui.button("清除评分").clicked() {
                                            ctx_act = Some(CtxAct::SetRating(idxs.clone(), 0));
                                            ui.close_menu();
                                        }
                                        for s in 1..=5u8 {
                                            if ui.button(format!("{s} 星")).clicked() {
                                                ctx_act = Some(CtxAct::SetRating(idxs.clone(), s));
                                                ui.close_menu();
                                            }
                                        }
                                    });
                                    ui.menu_button("批量色标", |ui| {
                                        let idxs: Vec<usize> = self
                                            .photos
                                            .iter()
                                            .enumerate()
                                            .filter(|(_, x)| self.selected.contains(&x.id))
                                            .map(|(i, _)| i)
                                            .collect();
                                        if ui.button("清除色标").clicked() {
                                            ctx_act = Some(CtxAct::SetColor(idxs.clone(), None));
                                            ui.close_menu();
                                        }
                                        for tag in ColorTag::ALL {
                                            if ui.button(tag.label()).clicked() {
                                                ctx_act = Some(CtxAct::SetColor(idxs.clone(), Some(tag)));
                                                ui.close_menu();
                                            }
                                        }
                                    });
                                    ui.separator();
                                    if ui.button(format!("移除选中图片（{n} 张）")).clicked() {
                                        ctx_act = Some(CtxAct::RemoveSelected);
                                        ui.close_menu();
                                    }
                                    if ui.button("取消多选").clicked() {
                                        ctx_act = Some(CtxAct::ClearSelection);
                                        ui.close_menu();
                                    }
                                } else {
                                    if ui.button("复制参数").clicked() {
                                        ctx_act = Some(CtxAct::Copy(index));
                                        ui.close_menu();
                                    }
                                    if ui.add_enabled(has_clipboard, egui::Button::new("粘贴参数到此图")).clicked() {
                                        ctx_act = Some(CtxAct::PasteOne(id));
                                        ui.close_menu();
                                    }
                                    ui.menu_button("同步选择项", |ui| {
                                        for (scope,label) in [(0,"全部参数"),(15,"基础调色"),(250,"仅色温和色调"),(251,"仅曝光"),(16,"曲线"),(17,"HSL"),(18,"颜色分级"),(19,"细节"),(20,"光影效果"),(21,"相机校准"),(2,"皮肤"),(5,"面部精修"),(14,"滤镜")]{
                                            if ui.button(label).clicked(){ctx_act=Some(CtxAct::SyncFrom(index,scope));ui.close_menu();}
                                        }
                                    });
                                    ui.separator();
                                    ui.menu_button("设置评分", |ui| {
                                        if ui.button("清除评分").clicked() {
                                            ctx_act = Some(CtxAct::SetRating(vec![index], 0));
                                            ui.close_menu();
                                        }
                                        for s in 1..=5u8 {
                                            if ui.button(format!("{s} 星")).clicked() {
                                                ctx_act = Some(CtxAct::SetRating(vec![index], s));
                                                ui.close_menu();
                                            }
                                        }
                                    });
                                    ui.menu_button("设置色标", |ui| {
                                        if ui.button("清除色标").clicked() {
                                            ctx_act = Some(CtxAct::SetColor(vec![index], None));
                                            ui.close_menu();
                                        }
                                        for tag in ColorTag::ALL {
                                            if ui.button(tag.label()).clicked() {
                                                ctx_act = Some(CtxAct::SetColor(vec![index], Some(tag)));
                                                ui.close_menu();
                                            }
                                        }
                                    });
                                    ui.separator();
                                    if ui.button("导出此图…").clicked() {
                                        ctx_act = Some(CtxAct::ExportOne(index));
                                        ui.close_menu();
                                    }
                                    if ui.button("移除图片").clicked() {
                                        ctx_act = Some(CtxAct::RemoveOne(id));
                                        ui.close_menu();
                                    }
                                }
                            });

                            ui.horizontal(|ui| {
                                ui.set_width(card_w);
                                ui.spacing_mut().item_spacing.x = 2.0;
                                ui.spacing_mut().interact_size = Vec2::splat(16.0);
                                ui.spacing_mut().button_padding = Vec2::ZERO;
                                let filename = egui::RichText::new(&name).size(10.0).color(
                                    if is_current { pal.text_primary } else { pal.text_muted },
                                );
                                ui.add_sized([card_w - 18.0, 16.0], egui::Label::new(filename).truncate())
                                    .on_hover_text(format!("{name}  ·  {photo_w} × {photo_h}"));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(egui::RichText::new("×").size(10.0).color(pal.text_muted))
                                                .frame(false),
                                        )
                                        .on_hover_text("移除此图")
                                        .clicked()
                                    {
                                        ctx_act = Some(CtxAct::RemoveOne(id));
                                    }
                                });
                            });
                        });
                    }
                });
            });

        if let Some((index, vis_pos, ctrl, shift)) = clicked {
            let id = self.photos[index].id;
            if ctrl {
                if !self.selected.remove(&id) {
                    self.selected.insert(id);
                }
            } else if shift {
                let anchor_pos = vis.iter().position(|&i| i == self.current).unwrap_or(vis_pos);
                let from = anchor_pos.min(vis_pos);
                let to = anchor_pos.max(vis_pos);
                for &i in &vis[from..=to] {
                    self.selected.insert(self.photos[i].id);
                }
            } else {
                self.selected.clear();
                if self.current != index {
                    let prev = (self.current < self.photos.len()).then_some(self.current);
                    self.switch_to(index, prev);
                }
            }
        }

        if let Some(act) = ctx_act {
            match act {
                CtxAct::Copy(idx) => self.copy_params_from(idx),
                CtxAct::PasteOne(id) => {
                    if let Some((params, crop)) = self.clipboard.clone() {
                        self.paste_params_to_ids(&[id], &params, crop);
                    }
                }
                CtxAct::PasteSelected => {
                    if let Some((params, crop)) = self.clipboard.clone() {
                        let ids: Vec<PhotoId> = self.selected.iter().copied().collect();
                        self.paste_params_to_ids(&ids, &params, crop);
                    }
                }
                CtxAct::SyncFrom(idx,scope) => {
                    let prev = (self.current < self.photos.len()).then_some(self.current);
                    if self.current != idx {
                        self.switch_to(idx, prev);
                    }
                    self.sync_params_to_targets_scoped(scope);
                }
                CtxAct::SyncFramepick(idx) => self.sync_framepick_group(idx),
                CtxAct::VirtualCopy(index)=>self.virtual_copy(index),
                CtxAct::MatchSeries(index)=>self.open_series(index),
                CtxAct::DeliverSeries(index)=>self.open_delivery(index,false),
                CtxAct::SetRating(idxs, star) => {
                    for i in idxs {
                        if let Some(p) = self.photos.get_mut(i) {
                            p.rating = star.min(5);
                        }
                    }
                    self.mark_autosave_dirty();
                    self.reconcile_current_with_filter();
                }
                CtxAct::SetColor(idxs, tag) => {
                    for i in idxs {
                        if let Some(p) = self.photos.get_mut(i) {
                            p.color_tag = tag;
                        }
                    }
                    self.mark_autosave_dirty();
                    self.reconcile_current_with_filter();
                }
                CtxAct::ExportOne(idx) => {
                    let prev = (self.current < self.photos.len()).then_some(self.current);
                    if self.current != idx {
                        self.switch_to(idx, prev);
                    }
                    self.export_dialog();
                }
                CtxAct::RemoveOne(id) => self.remove_photo(id),
                CtxAct::RemoveSelected => {
                    let ids: Vec<PhotoId> = self.selected.iter().copied().collect();
                    for id in ids {
                        self.remove_photo(id);
                    }
                }
                CtxAct::ClearSelection => self.selected.clear(),
            }
        }
    }

    // -----------------------------------------------------------------------
    // Central Image Canvas
    // -----------------------------------------------------------------------

    fn welcome(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let pal = theme::palette(self.theme_mode);
        let painter = ui.painter_at(rect);
        let dropping = ui.input(|i| !i.raw.hovered_files.is_empty());
        if dropping {
            painter.rect_stroke(rect.shrink(12.0), theme::SURFACE_RADIUS, Stroke::new(2.0_f32, pal.accent_border), egui::StrokeKind::Inside);
        }

        // Match the contact sheet and the action row to the same outside edges.
        let center = rect.center();
        let side = ((rect.width() - 48.0) / 3.0).clamp(72.0, 96.0);
        let sheet_width = side * 3.0 + theme::GAP * 2.0;
        let mut heading = center - Vec2::new(0.0, 42.0);
        if rect.height() >= 320.0 {
            let origin = center - Vec2::new(0.0, 70.0);
            let size = Vec2::new(side, side * 1.24);
            for (id, offset) in [("4-preset", -1.0), ("1-preset", 0.0), ("9-preset", 1.0)] {
                let Some(cover) = self.preset_covers.get(id) else { continue };
                let c = origin + Vec2::new(offset * (side + theme::GAP), 0.0);
                let photo = Rect::from_center_size(c, size);
                let ratio = cover.aspect_ratio() / photo.aspect_ratio();
                let uv = Vec2::new(ratio.recip().min(1.0), ratio.min(1.0));
                egui::Image::from_texture((cover.id(), size))
                    .uv(Rect::from_center_size(Pos2::new(0.5, 0.5), uv))
                    .corner_radius(theme::RADIUS)
                    .paint_at(ui, photo);
            }
            heading.y = origin.y + size.y * 0.5 + 38.0;
        }
        painter.text(
            heading, egui::Align2::CENTER_CENTER,
            if dropping { "松开以导入照片" } else { "拖入照片，开始修图" },
            egui::FontId::proportional(22.0), pal.text_primary,
        );
        painter.text(
            heading + Vec2::new(0.0, 31.0), egui::Align2::CENTER_CENTER,
            "支持批量导入   ·   JPG / PNG / TIFF / WebP / RAW / PSD",
            egui::FontId::proportional(12.0), pal.text_muted,
        );
        let actions = heading + Vec2::new(0.0, 82.0);
        let size = Vec2::new((sheet_width - theme::GAP) * 0.5, 36.0);
        let offset = Vec2::new((size.x + theme::GAP) * 0.5, 0.0);
        let import = egui::Button::new(egui::RichText::new("导入图片").strong().color(pal.chrome_bg))
            .fill(pal.text_primary).min_size(size);
        if ui.put(Rect::from_center_size(actions - offset, size), import)
            .on_hover_text("导入一张或多张图片 (Ctrl+O)").clicked()
        {
            self.open_dialog();
        }
        let project = egui::Button::new("打开工程").min_size(size)
            .stroke(Stroke::new(1.0_f32, pal.glass_border_strong));
        if ui.put(Rect::from_center_size(actions + offset, size), project).clicked() {
            self.open_project_dialog();
        }
    }

    /// Both halves use one transform and the exact pair displayed by the review panel.
    /// This view never mutates the live edit, its zoom, or its undo stack.
    fn trial_canvas(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(id) = self.photo().map(|p| p.id) else { return false };
        let Some(pending) = self.ai_pending.as_mut().filter(|p| p.belongs_to(id)) else { return false };
        let Some([a, b]) = pending.thumbs.as_ref() else { return false };
        let view = &mut pending.view;
        if view.face != pending.zoom_face {
            view.zoom = 1.;
            view.pan = Vec2::ZERO;
            view.image_size = None;
            view.face = pending.zoom_face;
        }
        let blind = pending.blind.is_some();
        let (before, after) = if blind { ("A", "B") } else { ("调整前", "试修效果") };
        let mut held = false;
        let pal = theme::current(ui.ctx());
        egui::Frame::new().fill(pal.chrome_bg)
            .inner_margin(egui::Margin::symmetric(12, 7))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut view.compare, false, after);
                    ui.selectable_value(&mut view.compare, true, "滑动对比");
                    held = ui.button(if blind { "按住看 A" } else { "按住看调整前" }).is_pointer_button_down_on();
                    ui.separator();
                    if ui.small_button("适应窗口").clicked() {
                        view.zoom = 1.;
                        view.pan = Vec2::ZERO;
                        view.split = 0.5;
                    }
                    ui.spacing_mut().slider_width = 76.;
                    ui.add(egui::Slider::new(&mut view.zoom, 0.1..=12.0).logarithmic(true).show_value(false));
                    ui.weak(format!("{:.0}%", view.zoom * 100.));
                });
            });
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let [w, h] = b.size();
        if let Some(previous) = view.image_size {
            let now = canvas_fit_rect(rect, (w, h), view.zoom, Vec2::ZERO).size();
            view.pan *= now.x / previous.x.max(1.);
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            let zoom = apply_zoom_scroll(view.zoom, scroll);
            let cursor = response.hover_pos().unwrap_or(rect.center()) - rect.center();
            (view.zoom, view.pan) = zoom_about_cursor(view.zoom, view.pan, cursor, 1., zoom);
        }
        if response.double_clicked() {
            view.zoom = if view.zoom > 1. { 1. } else { 2. };
            view.pan = Vec2::ZERO;
        }
        if response.drag_started() {
            view.sliding = view.compare && (view.zoom <= 1. || response.interact_pointer_pos()
                .is_some_and(|p| (p.x - (rect.left() + rect.width() * view.split)).abs() < 20.));
        }
        if response.dragged() {
            if view.sliding {
                if let Some(pos) = response.interact_pointer_pos() {
                    view.split = ((pos.x - rect.left()) / rect.width().max(1.)).clamp(0.02, 0.98);
                }
            } else {
                view.pan += response.drag_delta();
            }
        }
        let fit = canvas_fit_rect(rect, (w, h), view.zoom, Vec2::ZERO);
        view.image_size = Some(fit.size());
        let bounds = ((fit.size() - rect.size()) * 0.5).max(Vec2::ZERO);
        view.pan = view.pan.clamp(-bounds, bounds);
        let target = fit.translate(view.pan);
        let painter = ui.painter_at(rect);
        let uv = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.));
        painter.image(if held { a.id() } else { b.id() }, target, uv, Color32::WHITE);
        if view.compare && !held {
            let x = rect.left() + rect.width() * view.split;
            let mut left = rect;
            left.max.x = x;
            painter.with_clip_rect(left).image(a.id(), target, uv, Color32::WHITE);
            let visible = target.intersect(rect);
            if visible.left() <= x && x <= visible.right() {
                painter.vline(x, visible.y_range(), egui::Stroke::new(1.5_f32, Color32::WHITE));
                let center = egui::pos2(x, visible.center().y);
                painter.circle_filled(center, 12., Color32::from_black_alpha(186));
                painter.text(center, egui::Align2::CENTER_CENTER, "‹ ›", egui::FontId::proportional(14.), Color32::WHITE);
            }
            for (label, at, align) in [
                (before, visible.left_top() + Vec2::splat(8.), egui::Align2::LEFT_TOP),
                (after, visible.right_top() + Vec2::new(-8., 8.), egui::Align2::RIGHT_TOP),
            ] {
                let galley = painter.layout_no_wrap(label.into(), egui::FontId::proportional(12.), Color32::WHITE);
                let tag = align.anchor_size(at, galley.size());
                painter.rect_filled(tag.expand(4.), 4., Color32::from_black_alpha(176));
                painter.galley(tag.min, galley, Color32::WHITE);
            }
        }
        true
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let pal = theme::palette(self.theme_mode);
        let size = ui.available_size();
        self.last_canvas_size = Some(size);
        let sense = if self.photos.is_empty() { Sense::hover() } else { Sense::click_and_drag() };
        let (rect, response) = ui.allocate_exact_size(size, sense);
        let painter = ui.painter_at(rect);
        let ambient = self.photo().map(|p| p.ambient).unwrap_or_default();
        glass::paint_studio_backdrop(&painter, rect, self.theme_mode, ambient);

        if self.photos.is_empty() {
            self.last_photo_target = None;
            self.welcome(ui, rect);
            self.canvas_top_context_pill(ui.ctx(), rect);
            return;
        }

        if self.current == NO_CURRENT_PHOTO || self.current >= self.photos.len() {
            self.last_photo_target = None;
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "当前筛选条件下暂无可显示图片（可在底部重置筛选）",
                egui::FontId::proportional(15.0),
                pal.text_secondary,
            );
            return;
        }

        // Split divider dragging
        let mut dragging_split = false;
        if self.split_ab && !self.brush_mode && !self.face_select_mode {
            if let Some(pos) = response.interact_pointer_pos() {
                let split_x = self.split_x_cache;
                if response.drag_started() && (pos.x - split_x).abs() <= 12.0 {
                    self.dragging_split = true;
                }
                if self.dragging_split {
                    dragging_split = true;
                    if let Some(trect) = self.split_target_cache {
                        let w = trect.width().max(1.0);
                        self.split_pos = ((pos.x - trect.left()) / w).clamp(0.02, 0.98);
                    }
                }
            }
            if response.drag_stopped() {
                self.dragging_split = false;
            }
        }

        // Interactive crop handle dragging
        let overlay_on = self.crop_overlay && !self.brush_mode && !self.anchor_mode && !self.face_select_mode;
        let mut dragging_crop = false;
        if overlay_on {
            if response.drag_started() {
                if let (Some(pos), Some(crect)) = (response.interact_pointer_pos(), self.crop_rect_cache) {
                    self.crop_drag_handle = hit_crop_handle(crect, pos);
                    self.crop_drag_origin = Some(pos);
                    if self.crop_drag_handle.is_some() {
                        if let Some(photo) = self.photos.get_mut(self.current) {
                            let before = photo.snapshot("裁切");
                            photo.history.begin_drag(before);
                        }
                    }
                }
            }
            if let (Some(handle), Some(origin), Some(pos)) = (
                self.crop_drag_handle,
                self.crop_drag_origin,
                response.interact_pointer_pos(),
            ) {
                dragging_crop = true;
                if let Some(crect) = self.crop_rect_cache {
                    let dx = (pos.x - origin.x) / crect.width().max(1.0);
                    let dy = (pos.y - origin.y) / crect.height().max(1.0);
                    if let Some(photo) = self.photos.get_mut(self.current) {
                        photo.crop = apply_crop_handle_drag(photo.crop, handle, [dx, dy]);
                        photo.mark_crop_dirty();
                    }
                    self.crop_drag_origin = Some(pos);
                    self.autosave_dirty_at = Some(std::time::Instant::now());
                }
            }
            if response.drag_stopped() {
                if self.crop_drag_handle.is_some() {
                    if let Some(photo) = self.photos.get_mut(self.current) {
                        let now = photo.snapshot("裁切");
                        photo.history.end_drag(&now);
                    }
                }
                self.crop_drag_handle = None;
                self.crop_drag_origin = None;
            }
        }

        let local_mode = self.local_canvas_index(ui.ctx());
        if self.lens_focus_photo.is_some() && !self.photo().is_some_and(|p|
            self.lens_focus_photo==Some(p.id) && p.params.get_f32("bg_focus_mode")>0.
        ) { self.lens_focus_photo=None; }
        if self.moving_layer.is_some_and(|(id,i)|local_mode.is_some() || self.split_ab || self.brush_mode ||
            !self.photo().is_some_and(|p|p.id==id && p.params.image_layers.get(i).is_some_and(|l|l.enabled))) {
            self.moving_layer=None;
        }
        if response.dragged() && !self.brush_mode && !self.repair.active && !dragging_split && !dragging_crop && local_mode.is_none() && self.lens_focus_photo.is_none() && self.moving_layer.is_none() {
            self.pan += response.drag_delta();
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                let new_zoom = apply_zoom_scroll(self.zoom, scroll);
                let cursor = response.hover_pos().map(|p| p - rect.center()).unwrap_or(Vec2::ZERO);
                let (z, pan) = zoom_about_cursor(self.zoom, self.pan, cursor, 1.0, new_zoom);
                self.zoom = z;
                self.pan = pan;
            }
        }

        let space_held = ui.input(|i| i.key_down(egui::Key::Space));
        let text_focused = ui.ctx().wants_keyboard_input()
            || self.ai_prompt_focused
            || self.panel_search_focused
            || self.save_preset_dialog.is_some();
        let show_original = effective_show_original(
            self.show_original || self.compare_held,
            space_held,
            text_focused,
        );

        // Lazy upload of uncropped preview for crop overlay
        if overlay_on {
            let needs = self
                .photos
                .get(self.current)
                .map(|p| p.base_texture.is_none() || p.base_texture_key != (p.source_rev, p.lens_only()))
                .unwrap_or(false);
            if needs {
                if let Some(photo) = self.photos.get_mut(self.current) {
                    // Crop handles are defined on the full, lens-corrected source.
                    let lens = photo.lens_only();
                    let corrected = (!lens.is_identity()).then(|| lens.apply(&photo.base));
                    let image = match crate::monitor::frame(corrected.as_ref().unwrap_or(&photo.base),photo.developed.working_space,&self.monitor.profile) {
                        Ok(frame)=>frame.into_color_image(),
                        Err(e)=>{self.status=e; return;}
                    };
                    photo.base_texture = Some(ui.ctx().load_texture(
                        format!("cropbase-{}", photo.id.0),
                        image,
                        egui::TextureOptions::LINEAR,
                    ));
                    photo.base_texture_key = (photo.source_rev, lens);
                }
            }
        }

        let Some(photo) = self.photos.get(self.current) else { return };
        let texture = if show_original { photo.untouched.as_ref() } else { photo.texture.as_ref() };
        let Some(texture) = texture else {
            if let Some(err) = &photo.last_error {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("预览失败：{err}"),
                    egui::FontId::proportional(15.0),
                    pal.status_err,
                );
            } else {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "正在处理…",
                    egui::FontId::proportional(16.0),
                    pal.text_secondary,
                );
            }
            return;
        };

        let (tw, th) = if overlay_on {
            (photo.base.w, photo.base.h)
        } else if show_original {
            let s = texture.size();
            (s[0], s[1])
        } else {
            let shown = if photo.shown.0 == 0 { texture.size() } else { [photo.shown.0, photo.shown.1] };
            (shown[0], shown[1])
        };
        // Reserve a clean 56px bottom safe zone so at Fit (100%) the photo & bottom crop handle
        // never collide with the bottom-center floating Liquid Glass HUD capsule.
        let fit_rect = Rect::from_min_max(
            rect.left_top(),
            Pos2::new(rect.right(), (rect.bottom() - 56.0).max(rect.top() + 80.0)),
        );
        let render_zoom = motion::spring(
            ui.ctx(),
            egui::Id::new("canvas-zoom-spring"),
            self.zoom,
            SpringConfig::SNAPPY,
        )
        .clamp(0.1, 12.0);
        let target = canvas_fit_rect(fit_rect, (tw, th), render_zoom, self.pan);
        self.last_photo_target = Some(target);

        // Preserve every edge pixel of the photo, including at high zoom.
        glass::paint_shadow(&painter, target, self.theme_mode, 0);
        painter.image(
            texture.id(),
            target,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );

        if !show_original && !overlay_on && !self.split_ab && self.rail_tab==RailTab::Color {
            self.scopes.paint(&painter,target,photo.rendered_spec);
        }
        // Split A/B comparison
        let split_ready = self.split_ab && !show_original && photo.untouched.is_some() && photo.texture.is_some();
        if split_ready {
            let (left_uv, right_uv) = split_uv(self.split_pos);
            let split_x = target.left() + target.width() * self.split_pos.clamp(0.0, 1.0);
            let left_rect = Rect::from_min_max(target.left_top(), Pos2::new(split_x, target.bottom()));
            let right_rect = Rect::from_min_max(Pos2::new(split_x, target.top()), target.right_bottom());
            painter.image(photo.untouched.as_ref().unwrap().id(), left_rect, left_uv, Color32::WHITE);
            painter.image(photo.texture.as_ref().unwrap().id(), right_rect, right_uv, Color32::WHITE);
            self.split_x_cache = split_x;
            self.split_target_cache = Some(target);
            painter.line_segment(
                [Pos2::new(split_x, target.top()), Pos2::new(split_x, target.bottom())],
                Stroke::new(1.8_f32, Color32::WHITE),
            );
            painter.circle_filled(Pos2::new(split_x, target.center().y), 8.0, Color32::from_rgba_unmultiplied(24, 24, 28, 220));
            painter.circle_stroke(Pos2::new(split_x, target.center().y), 8.0, Stroke::new(1.5_f32, Color32::WHITE));
            painter.text(
                Pos2::new(split_x, target.center().y),
                egui::Align2::CENTER_CENTER,
                "↔",
                egui::FontId::proportional(10.0),
                Color32::WHITE,
            );

            // Exact "原图" and "精修" pill badges (preserved for e2e tests)
            let lb = Rect::from_min_size(target.left_top() + Vec2::new(8.0, 8.0), Vec2::new(40.0, 22.0));
            painter.rect_filled(lb, theme::INNER_RADIUS, Color32::from_black_alpha(170));
            painter.text(lb.center(), egui::Align2::CENTER_CENTER, "原图", egui::FontId::proportional(12.5), Color32::from_rgb(245, 200, 74));

            let rb = Rect::from_min_size(Pos2::new(target.right() - 48.0, target.top() + 8.0), Vec2::new(40.0, 22.0));
            painter.rect_filled(rb, theme::INNER_RADIUS, Color32::from_black_alpha(170));
            painter.text(rb.center(), egui::Align2::CENTER_CENTER, "精修", egui::FontId::proportional(12.5), theme::STATUS_OK);
        }

        // Interactive Crop Overlay
        if overlay_on {
            let base_tex = self.photos.get(self.current).and_then(|p| p.base_texture.clone());
            if let Some(tex) = base_tex {
                painter.image(tex.id(), target, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
            let crop = self.photos.get(self.current).map(|p| p.crop).unwrap_or(Crop::FULL);
            let crect = Rect::from_min_max(
                Pos2::new(target.left() + crop.x * target.width(), target.top() + crop.y * target.height()),
                Pos2::new(
                    target.left() + (crop.x + crop.w) * target.width(),
                    target.top() + (crop.y + crop.h) * target.height(),
                ),
            );
            self.crop_rect_cache = Some(crect);
            let dark = Color32::from_black_alpha(150);
            painter.rect_filled(Rect::from_min_max(target.left_top(), Pos2::new(crect.left(), target.bottom())), 0.0, dark);
            painter.rect_filled(Rect::from_min_max(Pos2::new(crect.right(), target.top()), target.right_bottom()), 0.0, dark);
            painter.rect_filled(Rect::from_min_max(Pos2::new(crect.left(), target.top()), Pos2::new(crect.right(), crect.top())), 0.0, dark);
            painter.rect_filled(Rect::from_min_max(Pos2::new(crect.left(), crect.bottom()), Pos2::new(crect.right(), target.bottom())), 0.0, dark);
            painter.rect_stroke(crect, 0.0, Stroke::new(1.8_f32, Color32::WHITE), egui::StrokeKind::Middle);
            let thin = Stroke::new(0.8_f32, Color32::from_white_alpha(140));
            for k in 1..3 {
                let fx = crect.left() + crect.width() * (k as f32 / 3.0);
                let fy = crect.top() + crect.height() * (k as f32 / 3.0);
                painter.line_segment([Pos2::new(fx, crect.top()), Pos2::new(fx, crect.bottom())], thin);
                painter.line_segment([Pos2::new(crect.left(), fy), Pos2::new(crect.right(), fy)], thin);
            }
            for (hx, hy) in [
                (crect.left(), crect.top()),
                (crect.right(), crect.top()),
                (crect.left(), crect.bottom()),
                (crect.right(), crect.bottom()),
                (crect.center().x, crect.top()),
                (crect.center().x, crect.bottom()),
                (crect.left(), crect.center().y),
                (crect.right(), crect.center().y),
            ] {
                let hr = Rect::from_center_size(Pos2::new(hx, hy), Vec2::splat(8.0));
                painter.rect_filled(hr, CornerRadius::same(1), Color32::WHITE);
                painter.rect_stroke(hr, CornerRadius::same(1), Stroke::new(1.0_f32, Color32::from_rgb(24, 24, 28)), egui::StrokeKind::Middle);
            }
        }

        // Status overlay pills
        if show_original {
            let badge = Rect::from_min_size(rect.left_top() + Vec2::new(12.0, 10.0), Vec2::new(46.0, 24.0));
            painter.rect_filled(badge, theme::INNER_RADIUS, Color32::from_black_alpha(180));
            painter.text(badge.center(), egui::Align2::CENTER_CENTER, "原图", egui::FontId::proportional(13.5), Color32::from_rgb(245, 200, 74));
        }

        let expected_spec = self.expected_render_spec(&self.photos[self.current]);
        let photo = &self.photos[self.current];
        if let Some(err) = &photo.last_error {
            painter.text(
                rect.right_top() + Vec2::new(-12.0, 10.0),
                egui::Align2::RIGHT_TOP,
                format!("预览失败（保留上一帧）：{err}"),
                egui::FontId::proportional(12.5),
                theme::STATUS_ERR,
            );
        } else if photo.rendered_spec != Some(expected_spec) || self.preview.is_busy() {
            let pill = Rect::from_min_size(Pos2::new(rect.right() - 104.0, rect.top() + 10.0), Vec2::new(92.0, 22.0));
            painter.rect_filled(pill, theme::RADIUS, pal.glass_capsule_bg);
            painter.rect_stroke(pill, theme::RADIUS, Stroke::new(1.0_f32, pal.glass_border_strong), egui::StrokeKind::Middle);
            painter.text(pill.center(), egui::Align2::CENTER_CENTER, "更新预览中…", egui::FontId::proportional(11.5), pal.text_primary);
        }

        // Multi-face selection overlay (matching legacy face_selector.js)
        if self.face_select_mode {
            let faces = self.photos[self.current].detected_faces.clone();
            let active_idx = self.photos[self.current].active_face_idx;
            let mut clicked_face: Option<usize> = None;
            let hover_pos = response.hover_pos();
            let click_pos = response.clicked().then(|| response.interact_pointer_pos()).flatten();
            for (idx, face) in faces.iter().enumerate() {
                let [bx, by, bw, bh] = face.bbox;
                let frect = Rect::from_min_size(
                    Pos2::new(target.left() + bx * target.width(), target.top() + by * target.height()),
                    Vec2::new(bw * target.width(), bh * target.height()),
                );
                let is_active = active_idx == Some(idx);
                let is_hover = hover_pos.map_or(false, |p| frect.contains(p));
                let stroke_col = if is_active {
                    theme::ACCENT
                } else if is_hover {
                    Color32::WHITE
                } else {
                    Color32::from_white_alpha(180)
                };
                if is_active {
                    painter.rect_filled(frect, theme::RADIUS, Color32::from_rgba_unmultiplied(38, 132, 245, 28));
                }
                painter.rect_stroke(frect, theme::RADIUS, Stroke::new(if is_active { 2.2_f32 } else { 1.5_f32 }, stroke_col), egui::StrokeKind::Middle);
                let tag_rect = Rect::from_min_size(frect.left_top() + Vec2::new(4.0, 4.0), Vec2::new(34.0, 18.0));
                painter.rect_filled(tag_rect, theme::INNER_RADIUS, if is_active { theme::ACCENT } else { Color32::from_black_alpha(180) });
                painter.text(
                    tag_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("#{}", idx + 1),
                    egui::FontId::proportional(11.0),
                    Color32::WHITE,
                );
                if let Some(cp) = click_pos {
                    if frect.contains(cp) {
                        clicked_face = Some(idx);
                    }
                }
            }
            if let Some(idx) = clicked_face {
                self.select_detected_face(idx);
            }
        }

        // Manual 4-point anchor placement
        if self.anchor_mode {
            if let Some(pos) = response.interact_pointer_pos() {
                if response.clicked() {
                    let norm = [
                        (pos.x - target.left()) / target.width().max(1.0),
                        (pos.y - target.top()) / target.height().max(1.0),
                    ];
                    self.anchor_points.push(norm);
                    if self.anchor_points.len() == 4 {
                        let p = &self.anchor_points;
                        let anchors = Anchors {
                            left_eye: p[0],
                            right_eye: p[1],
                            nose: p[2],
                            chin: p[3],
                            ..Default::default()
                        };
                        self.edit_current("手动锚点", false, |ph| ph.anchors = Some(anchors));
                        self.status = "锚点已设置：左眼、右眼、鼻子、下巴".to_string();
                        self.anchor_points.clear();
                        self.anchor_mode = false;
                    }
                }
            }
        }
        for (i, point) in self.anchor_points.iter().enumerate() {
            let pos = Pos2::new(target.left() + point[0] * target.width(), target.top() + point[1] * target.height());
            painter.circle_filled(pos, 4.0, theme::ACCENT_HOVER);
            painter.text(
                pos + Vec2::new(6.0, -6.0),
                egui::Align2::LEFT_BOTTOM,
                ["左眼", "右眼", "鼻子", "下巴"][i.min(3)],
                egui::FontId::proportional(11.5),
                theme::ACCENT_HOVER,
            );
        }
        if self.anchor_mode || self.face_select_mode {
            if let Some(anchors) = self.photos.get(self.current).and_then(|p| p.anchors) {
                for (point, label) in [anchors.left_eye, anchors.right_eye, anchors.nose, anchors.chin]
                    .iter()
                    .zip(["左眼", "右眼", "鼻子", "下巴"])
                {
                    let pos = Pos2::new(target.left() + point[0] * target.width(), target.top() + point[1] * target.height());
                    painter.circle_stroke(pos, 4.5, Stroke::new(1.4_f32, theme::ACCENT_HOVER));
                    painter.text(pos + Vec2::new(6.0, -6.0), egui::Align2::LEFT_BOTTOM, label, egui::FontId::proportional(11.0), theme::ACCENT_HOVER);
                }
            }
        }

        if self.lens_focus_photo.is_some() && !show_original && target.is_positive() {
            let photo=&self.photos[self.current];
            let old=target.min+target.size()*Vec2::new(
                effective_param(&photo.params,"bg_focus_x"),effective_param(&photo.params,"bg_focus_y")
            )*0.01;
            if let Some(pos)=response.hover_pos().filter(|p|target.contains(*p)) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                if response.clicked_by(egui::PointerButton::Primary) {
                    let uv=(pos-target.min)/target.size()*100.;
                    self.edit_current("点选对焦位置",false,|p|{
                        p.params.set_f32("bg_focus_x",uv.x);
                        p.params.set_f32("bg_focus_y",uv.y);
                    });
                    self.lens_focus_photo=None;
                }
            }
            painter.circle_stroke(old,8.,Stroke::new(3.0_f32,Color32::BLACK));
            painter.circle_stroke(old,8.,Stroke::new(1.5_f32,Color32::WHITE));
        }
        if let Some((_,index))=self.moving_layer.filter(|_| !show_original && target.is_positive()) {
            self.move_image_layer(&response,&painter,target,index);
        }
        if let Some(index) = local_mode.filter(|_| !show_original) {
            self.local_canvas(&response, &painter, target, index);
        }

        if self.repair.active {
            self.repair_canvas(&response, &painter, target, show_original);
        }

        if self.brush_mode && !show_original && !self.split_ab {
            self.freeze_canvas(&response, &painter, target);
            let to_norm = |p: Pos2| [
                (p.x - target.left()) / target.width().max(1.0),
                (p.y - target.top()) / target.height().max(1.0),
            ];
            let ring_col = match self.brush_kind {
                BrushKind::Push => Color32::from_rgb(245, 200, 74),
                BrushKind::PushLeft => Color32::from_rgb(255, 205, 128),
                BrushKind::TwirlCw | BrushKind::TwirlCcw => Color32::from_rgb(187, 157, 255),
                BrushKind::Pinch => Color32::from_rgb(74, 210, 245),
                BrushKind::Bloat => Color32::from_rgb(248, 128, 86),
                BrushKind::Restore => Color32::from_rgb(86, 214, 134),
                BrushKind::Smooth => Color32::from_rgb(103, 217, 192),
                BrushKind::Freeze => Color32::from_rgb(255, 94, 112),
                BrushKind::Thaw => Color32::from_rgb(119, 220, 255),
            };
            let radius_px = self.brush_radius * target.width().max(target.height());
            if let Some(pos) = response.hover_pos() {
                painter.circle_stroke(pos, radius_px, Stroke::new(1.6_f32, ring_col));
                painter.circle_filled(pos, 2.5, Color32::WHITE);
            }
            match self.brush_kind {
                BrushKind::Freeze | BrushKind::Thaw | BrushKind::PushLeft | BrushKind::Smooth => {}
                BrushKind::Push => {
                    if response.drag_started() {
                        self.drag_from = response.interact_pointer_pos();
                    }
                    if response.drag_stopped() {
                        if let (Some(a), Some(b)) = (self.drag_from, response.interact_pointer_pos()) {
                            let push = Push {
                                from: to_norm(a),
                                to: to_norm(b),
                                radius: self.brush_radius,
                                strength: self.brush_strength,
                            };
                            if self.edit_current("液化推挤", false, |ph| ph.liquify.push(push)) {
                                let n = self.photo().map(|p| p.liquify.total_count()).unwrap_or(0);
                                self.status = format!("液化推挤：共 {n} 笔");
                            }
                        }
                        self.drag_from = None;
                    }
                }
                BrushKind::Pinch | BrushKind::Bloat | BrushKind::Restore | BrushKind::TwirlCw | BrushKind::TwirlCcw => {
                    let kind = self.brush_kind;
                    let kind_lbl = match kind {
                        BrushKind::Pinch => "液化收缩",
                        BrushKind::Bloat => "液化膨胀",
                        BrushKind::Restore => "液化还原",
                        BrushKind::TwirlCw => "顺时针旋转",
                        BrushKind::TwirlCcw => "逆时针旋转",
                        _ => unreachable!(),
                    };
                    if response.drag_started() {
                        if let Some(pos) = response.interact_pointer_pos() {
                            if let Some(ph) = self.photos.get_mut(self.current) {
                                let before = ph.snapshot(kind_lbl);
                                ph.history.begin_drag(before);
                                ph.liquify.add_stroke(BrushStroke {
                                    kind,
                                    center: to_norm(pos),
                                    radius: self.brush_radius,
                                    strength: self.brush_strength,
                                });
                                ph.mark_recipe_dirty();
                                self.autosave_dirty_at = Some(std::time::Instant::now());
                            }
                            self.brush_last_dab = Some(pos);
                        }
                    } else if response.dragged() {
                        if let Some(pos) = response.interact_pointer_pos() {
                            let spacing = (radius_px * 0.35).max(10.0);
                            let should_dab = self
                                .brush_last_dab
                                .map(|prev| prev.distance(pos) >= spacing)
                                .unwrap_or(true);
                            if should_dab {
                                if let Some(ph) = self.photos.get_mut(self.current) {
                                    ph.liquify.add_stroke(BrushStroke {
                                        kind,
                                        center: to_norm(pos),
                                        radius: self.brush_radius,
                                        strength: self.brush_strength,
                                    });
                                    ph.mark_recipe_dirty();
                                    self.autosave_dirty_at = Some(std::time::Instant::now());
                                }
                                self.brush_last_dab = Some(pos);
                            }
                        }
                    } else if response.drag_stopped() {
                        if let Some(ph) = self.photos.get_mut(self.current) {
                            let now = ph.snapshot(kind_lbl);
                            ph.history.end_drag(&now);
                            let n = ph.liquify.total_count();
                            self.status = format!("{kind_lbl}：共 {n} 笔");
                        }
                        self.brush_last_dab = None;
                    } else if response.clicked() {
                        if let Some(pos) = response.interact_pointer_pos() {
                            let stroke = BrushStroke {
                                kind,
                                center: to_norm(pos),
                                radius: self.brush_radius,
                                strength: self.brush_strength,
                            };
                            if self.edit_current(kind_lbl, false, |ph| ph.liquify.add_stroke(stroke)) {
                                let n = self.photo().map(|p| p.liquify.total_count()).unwrap_or(0);
                                self.status = format!("{kind_lbl}：共 {n} 笔");
                            }
                        }
                    }
                }
            }
        } else {
            self.drag_from = None;
            self.brush_last_dab = None;
            self.freeze_dabs.clear();
        }

        // Contextual Top-Center Floating Pill (only visible when previewing, liquifying, selecting face, or restoring)
        self.canvas_top_context_pill(ui.ctx(), rect);

        // Immersive Floating Bottom-Center Glass HUD Capsule
        self.canvas_bottom_hud(ui.ctx(), rect);
    }

    pub(crate) fn activate_liquify(&mut self, kind: BrushKind) {
        self.brush_mode = true;
        self.brush_kind = kind;
        self.repair.stop();
        self.crop_overlay = false;
        self.anchor_mode = false;
        self.face_select_mode = false;
        self.split_ab = false;
        self.show_original = false;
        self.freeze_dabs.clear();
    }

    fn freeze_canvas(&mut self, response: &egui::Response, painter: &egui::Painter, target: Rect) {
        let kind = self.brush_kind;
        let primary = egui::PointerButton::Primary;
        let release = response.clicked_by(primary) || response.drag_stopped_by(primary);
        let size = target.size().max(Vec2::splat(1.));
        let lateral = kind == BrushKind::PushLeft;
        let path = lateral || kind == BrushKind::Smooth;
        if (kind.is_mask() || path) && (release || response.dragged_by(primary)) {
            let origin = response.ctx.input(|i| i.pointer.press_origin());
            let start = response.drag_started_by(primary) || response.clicked_by(primary);
            if start { self.freeze_dabs.clear(); }
            let radius = self.brush_radius;
            let spacing = (radius * size.x.max(size.y) * 0.35).max(1.);
            for point in [origin.filter(|_| start), response.interact_pointer_pos()].into_iter().flatten() {
                if !target.contains(point) { continue; }
                let end = (point - target.min) / size;
                let last = self.freeze_dabs.last().map(|s| Vec2::new(s.center[0], s.center[1]));
                let from = last.unwrap_or(end);
                let distance = ((from - end) * size).length();
                if last.is_some() && (distance < 0.5 || (!release && distance < spacing)) { continue; }
                let steps = ((distance / spacing).ceil() as usize).max(1);
                for i in 1..=steps {
                    let p = from + (end - from) * (i as f32 / steps as f32);
                    self.freeze_dabs.push(BrushStroke { kind, center: [p.x, p.y], radius,
                        strength: if path { self.brush_strength } else { 1. } });
                }
            }
            if release && !self.freeze_dabs.is_empty() {
                let dabs = std::mem::take(&mut self.freeze_dabs);
                if lateral {
                    if dabs.len() > 1 {
                        self.edit_current("液化左推", false, |ph| ph.liquify.push_left(dabs));
                    }
                } else if kind == BrushKind::Smooth {
                    self.edit_current("液化平滑", false, |ph| ph.liquify.smooth(dabs));
                } else if kind == BrushKind::Freeze || self.photo().is_some_and(|p| p.liquify.has_freeze()) {
                    let label = if kind == BrushKind::Freeze { "冻结液化区域" } else { "解冻液化区域" };
                    self.edit_current(label, false, |ph| ph.liquify.paint_freeze(dabs));
                }
            }
        }
        let Some(photo) = self.photo() else { return };
        if path && !self.freeze_dabs.is_empty() {
            let clip = painter.with_clip_rect(target.intersect(painter.clip_rect()));
            let pos = |s: &BrushStroke| target.min + size * Vec2::new(s.center[0], s.center[1]);
            for pair in self.freeze_dabs.windows(2) {
                clip.line_segment([pos(&pair[0]), pos(&pair[1])], (1.5, Color32::WHITE));
            }
        }
        if !photo.liquify.has_freeze() && (path || self.freeze_dabs.is_empty()) { return; }
        // A single bounded texture overlays the canvas only. The export engine
        // independently evaluates the same dabs at the final image size.
        let scale = (768. / size.x.max(size.y)).min(1.);
        let [w, h] = [(size.x * scale).round().max(1.) as usize, (size.y * scale).round().max(1.) as usize];
        let key = egui::Id::new(("freeze", photo.id.0, photo.recipe_gen, w, h));
        let cache = egui::Id::new("liquify-freeze-overlay");
        let cached = response.ctx.data(|d| d.get_temp::<(egui::Id, egui::TextureHandle)>(cache));
        let tex = if let Some((_, handle)) = cached.filter(|(k, _)| *k == key && self.freeze_dabs.is_empty()) {
            handle
        } else {
            let mut overlay = Liquify::default();
            overlay.strokes.extend(photo.liquify.strokes.iter().filter(|s| s.kind.is_mask()).copied());
            overlay.strokes.extend_from_slice(&self.freeze_dabs);
            let pixels = overlay.freeze_mask(w, h).into_iter()
                .map(|a| Color32::from_rgba_unmultiplied(255, 55, 92, a / 2)).collect();
            let image = egui::ColorImage { size: [w, h], pixels };
            let tex = response.ctx.load_texture("liquify-freeze", image, egui::TextureOptions::LINEAR);
            if self.freeze_dabs.is_empty() {
                response.ctx.data_mut(|d| d.insert_temp(cache, (key, tex.clone())));
            }
            tex
        };
        painter.image(tex.id(), target, Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)), Color32::WHITE);
    }

    fn canvas_top_context_pill(&mut self, ctx: &egui::Context, canvas_rect: Rect) {
        if self.subscription.open || self.show_ai_controls || self.lab.open {return;}
        if self.show_settings_window || self.show_task_center || self.save_preset_dialog.is_some() {
            return;
        }
        let override_banner = self.active_preview_override().map(|(_, _, _, lbl)| lbl);
        let has_error = self.photo().and_then(|p| p.last_error.as_ref()).is_some();
        let has_autosave = self.autosave_offer.is_some();
        let show = override_banner.is_some()
            || self.brush_mode
            || self.face_select_mode
            || has_autosave
            || has_error;
        let pop_t = motion::spring_bool(
            ctx,
            egui::Id::new("canvas-top-pill-pop"),
            show && canvas_rect.width() >= 260.0,
            SpringConfig::FLUID,
        );
        if !show || canvas_rect.width() < 260.0 || pop_t <= 0.02 {
            return;
        }
        let pal = theme::palette(self.theme_mode);
        let slide_y = (1.0 - pop_t.clamp(0.0, 1.0)) * -10.0;
        let backdrop_tex = self.photo().and_then(|p| p.glass_backdrop.clone());
        let photo_target = self.last_photo_target;

        egui::Area::new(egui::Id::new("canvas-top-context-pill"))
            .order(egui::Order::Middle)
            .movable(false)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(Pos2::new(canvas_rect.center().x, canvas_rect.top() + 14.0 + slide_y))
            .show(ctx, |ui| {
                let ptr = ctx.pointer_hover_pos();
                let rect_id = egui::Id::new("canvas-top-pill-rect");
                if let Some(prev_rect) = ctx.data(|d| d.get_temp::<Rect>(rect_id)) {
                    let hovered = ptr.map_or(false, |p| prev_rect.contains(p));
                    let p = ui.painter();
                    glass::paint_shadow(p, prev_rect, self.theme_mode, theme::SURFACE_RADIUS);
                    glass::paint_refracted_photo_backdrop(
                        p,
                        prev_rect,
                        photo_target,
                        backdrop_tex.as_ref(),
                        if self.theme_mode == ThemeMode::LuminousGlass { 125 } else { 85 },
                    );
                    glass::paint_glass_surface(
                        p,
                        prev_rect,
                        theme::SURFACE_RADIUS,
                        GlassKind::FloatingCapsule,
                        self.theme_mode,
                        if hovered { 0.85 } else { 0.25 },
                        0.2,
                        ptr,
                    );
                }

                let frame_resp = egui::Frame::new()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(egui::Margin::symmetric(14, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if let Some(banner) = override_banner {
                                ui.painter().circle_filled(
                                    ui.cursor().min + Vec2::new(4.0, 9.0),
                                    3.4,
                                    pal.accent,
                                );
                                ui.add_space(10.0);
                                ui.label(egui::RichText::new(banner).size(11.5).strong().color(pal.text_primary));
                            } else if self.brush_mode {
                                let compact = canvas_rect.width() < 740.;
                                let brushes = [
                                    (BrushKind::Push, "推挤"), (BrushKind::Pinch, "收缩"),
                                    (BrushKind::Bloat, "膨胀"), (BrushKind::Restore, "还原"),
                                    (BrushKind::TwirlCcw, "左旋"), (BrushKind::TwirlCw, "右旋"),
                                    (BrushKind::PushLeft, "左推"), (BrushKind::Smooth, "平滑"),
                                    (BrushKind::Freeze, "冻结"), (BrushKind::Thaw, "解冻"),
                                ];
                                let dropdown = canvas_rect.width() < 590.;
                                if dropdown {
                                    let current = brushes.iter().find(|(kind, _)| *kind == self.brush_kind)
                                        .map_or("液化", |(_, label)| *label);
                                    egui::ComboBox::from_id_salt("liquify-compact-brush")
                                        .width(86.).selected_text(current).show_ui(ui, |ui| {
                                            for (kind, lbl) in brushes {
                                                if ui.selectable_label(self.brush_kind == kind, lbl).clicked() {
                                                    self.activate_liquify(kind);
                                                }
                                            }
                                        });
                                }
                                for (kind, lbl) in brushes.into_iter().filter(|_| !dropdown) {
                                    let active = self.brush_kind == kind;
                                    let btn = egui::Button::new(
                                        egui::RichText::new(lbl)
                                            .size(11.0)
                                            .color(if active { pal.text_primary } else { pal.text_secondary }),
                                    )
                                    .fill(if active { pal.accent_glass } else { pal.glass_card_bg })
                                    .stroke(Stroke::new(
                                        1.0_f32,
                                        if active { pal.accent_border } else { pal.glass_border },
                                    ))
                                    .corner_radius(theme::RADIUS)
                                    .min_size(Vec2::new(if compact { 30. } else { 44. }, theme::CONTROL_H));
                                    if ui.add(btn).clicked() {
                                        self.activate_liquify(kind);
                                    }
                                }
                                ui.separator();
                                if !compact {
                                    ui.label(
                                        egui::RichText::new(format!("半径 {:.0}%", self.brush_radius * 100.0))
                                            .size(11.0)
                                            .color(pal.badge_beta_fg),
                                    );
                                }
                                if canvas_rect.width() >= 410. && ui.small_button("撤销一笔").clicked() {
                                    self.edit_current("撤销液化", false, |p| p.liquify.undo());
                                }
                                if ui.small_button("退出").clicked() {
                                    self.brush_mode = false;
                                }
                            } else if self.face_select_mode {
                                ui.label(
                                    egui::RichText::new("点击人脸框切换目标人脸 · Esc 退出")
                                        .size(11.5)
                                        .color(pal.text_primary),
                                );
                                if ui.small_button("完成").clicked() {
                                    self.face_select_mode = false;
                                }
                            } else if let Some(session) = &self.autosave_offer {
                                ui.colored_label(
                                    pal.status_ok,
                                    format!("发现上次自动暂存（{} 张）", session.photos.len()),
                                );
                                if ui.small_button("恢复").clicked() {
                                    self.restore_autosave();
                                }
                                if ui.small_button("忽略").clicked() {
                                    self.ignore_autosave();
                                }
                            } else if has_error {
                                ui.colored_label(pal.status_err, "预览渲染出错");
                                if ui.small_button("重试预览").clicked() {
                                    self.retry_preview();
                                }
                            }
                        });
                    });
                let cur_rect = frame_resp.response.rect;
                if ctx.data(|d| d.get_temp::<Rect>(rect_id)) != Some(cur_rect) {
                    ctx.data_mut(|d| d.insert_temp(rect_id, cur_rect));
                    ctx.request_repaint();
                }
            });
    }

    fn canvas_bottom_hud(&mut self, ctx: &egui::Context, canvas_rect: Rect) {
        if self.subscription.open || self.show_ai_controls || self.lab.open {return;}
        if self.show_settings_window || self.show_task_center || self.save_preset_dialog.is_some() {
            return;
        }
        if canvas_rect.width() < 260.0 || canvas_rect.height() < 120.0 {
            return;
        }
        let pal = theme::palette(self.theme_mode);
        let backdrop_tex = self.photo().and_then(|p| p.glass_backdrop.clone());
        let photo_target = self.last_photo_target;
        let ptr = ctx.pointer_hover_pos();

        egui::Area::new(egui::Id::new("canvas-bottom-hud"))
            .order(egui::Order::Middle)
            .movable(false)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(Pos2::new(canvas_rect.center().x, canvas_rect.bottom() - 14.0))
            .show(ctx, |ui| {
                // Paint true Apple Liquid Glass capsule using previous-frame measured rect (zero jitter)
                let rect_id = egui::Id::new("canvas-bottom-hud-rect");
                if let Some(prev_rect) = ctx.data(|d| d.get_temp::<Rect>(rect_id)) {
                    let hovered = ptr.map_or(false, |p| prev_rect.contains(p));
                    let hov_t = motion::spring_bool(ctx, egui::Id::new("hud-glass-hov"), hovered, SpringConfig::SNAPPY);
                    let p = ui.painter();
                    glass::paint_shadow(p, prev_rect, self.theme_mode, theme::SURFACE_RADIUS);
                    glass::paint_refracted_photo_backdrop(
                        p,
                        prev_rect,
                        photo_target,
                        backdrop_tex.as_ref(),
                        if self.theme_mode == ThemeMode::LuminousGlass { 130 } else { 90 },
                    );
                    glass::paint_glass_surface(
                        p,
                        prev_rect,
                        theme::SURFACE_RADIUS,
                        GlassKind::FloatingCapsule,
                        self.theme_mode,
                        hov_t,
                        0.0,
                        ptr,
                    );
                }

                let frame_resp = egui::Frame::new()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().interact_size.y = theme::CONTROL_H;
                            ui.spacing_mut().item_spacing.x = if canvas_rect.width() < 460.0 { 1.0 } else { 3.0 };
                            ui.spacing_mut().button_padding.x = 6.0;
                            let has_photo = self.photo().is_some();
                            let canvas_size = self.last_canvas_size.unwrap_or(Vec2::new(900.0, 620.0));
                            let img_size = self.photo().map(|p| (p.base.w, p.base.h)).unwrap_or((1, 1));

                            let zoom_txt = if (self.zoom - 1.0).abs() < 0.01 {
                                "适应".to_string()
                            } else {
                                format!("{:.0}%", self.zoom * 100.0)
                            };
                            egui::ComboBox::from_id_salt("zoom-select")
                                .selected_text(zoom_txt)
                                .width(60.0)
                                .show_ui(ui, |ui| {
                                    if ui.selectable_label((self.zoom - 1.0).abs() < 0.01, "适应画布 (Ctrl+0)").clicked() {
                                        self.zoom = 1.0;
                                        self.pan = Vec2::ZERO;
                                    }
                                    for pct in [50.0f32, 100.0, 200.0, 300.0, 400.0, 500.0] {
                                        if ui.selectable_label(false, format!("{pct:.0}%")).clicked() {
                                            self.zoom = pixel_zoom_for(canvas_size, img_size, pct / 100.0);
                                            self.pan = Vec2::ZERO;
                                        }
                                    }
                                });
                            if widgets::toolbar_icon_button(ui, Icon::ZoomOut, "缩小 (Ctrl+-)", false, has_photo).clicked() {
                                self.zoom = (self.zoom / 1.25).clamp(0.1, 12.0);
                            }
                            if widgets::toolbar_icon_button(ui, Icon::ZoomIn, "放大 (Ctrl+=)", false, has_photo).clicked() {
                                self.zoom = (self.zoom * 1.25).clamp(0.1, 12.0);
                            }
                            if widgets::toolbar_icon_button(ui, Icon::ZoomFit, "适应画布 (Ctrl+0)", false, has_photo).clicked() {
                                self.zoom = 1.0;
                                self.pan = Vec2::ZERO;
                            }

                            ui.separator();

                            let is_hand = !self.brush_mode && !self.repair.active && !self.crop_overlay && !self.face_select_mode
                                && !self.anchor_mode && self.local_canvas_index(ctx).is_none() && self.moving_layer.is_none();
                            if widgets::toolbar_icon_button(ui, Icon::Hand, "抓手平移模式", is_hand, true).clicked() {
                                self.clear_local_canvas(ctx);
                                self.moving_layer=None;
                                self.repair.stop();
                                self.brush_mode = false;
                                self.crop_overlay = false;
                                self.face_select_mode = false;
                                self.anchor_mode = false;
                            }
                            if widgets::toolbar_icon_button(ui, Icon::Liquify, "液化笔刷（推挤、收缩、膨胀、还原、旋转、左推、冻结、解冻）", self.brush_mode, has_photo).clicked() {
                                self.brush_mode = !self.brush_mode;
                                if self.brush_mode {
                                    self.activate_liquify(self.brush_kind);
                                }
                            }
                            if widgets::toolbar_icon_button(ui, Icon::SplitAb, "分屏 A/B 对比", self.split_ab, has_photo).clicked() {
                                self.split_ab = !self.split_ab;
                                self.repair.stop();
                            }
                            if widgets::toolbar_icon_button(ui, Icon::Compare, "切换原图/精修（或按住空格）", self.show_original, has_photo).clicked() {
                                self.show_original = !self.show_original;
                            }

                            if canvas_rect.width() >= 548.0 {
                                ui.separator();
                                let action = |label| egui::Button::new(label).frame(false)
                                    .min_size(Vec2::new(40.0, theme::CONTROL_H));
                                if ui.add_enabled(has_photo, action("复制")).on_hover_text("复制当前参数 (Ctrl+C)").clicked() {
                                    self.copy_params();
                                }
                                if ui
                                    .add_enabled(self.clipboard.is_some() && self.photos.len() > 1, action("粘贴"))
                                    .on_hover_text("粘贴参数到选中照片 (Ctrl+V)")
                                    .clicked()
                                {
                                    self.paste_params();
                                }
                            }

                            ui.separator();

                            let toggle = |label: &'static str, active| {
                                let fg = if active { pal.accent_hover } else { pal.text_secondary };
                                egui::Button::new(egui::RichText::new(label).size(11.5).color(fg))
                                    .fill(if active { pal.accent_glass } else { Color32::TRANSPARENT })
                                    .min_size(Vec2::new(40.0, theme::CONTROL_H))
                            };
                            let f_btn = toggle("选片", self.show_filmstrip);
                            if ui
                                .add(f_btn)
                                .on_hover_text(if self.show_filmstrip { "隐藏底部选片栏" } else { "显示底部选片栏" })
                                .clicked()
                            {
                                self.show_filmstrip = !self.show_filmstrip;
                            }
                            let presets_active = self.show_preset_panel && self.rail_tab == RailTab::Portrait;
                            let p_btn = toggle("预设", presets_active);
                            if ui
                                .add(p_btn)
                                .on_hover_text(if presets_active { "收起人像预设栏" } else { "展开人像预设栏" })
                                .clicked()
                            {
                                if self.rail_tab != RailTab::Portrait {
                                    self.set_rail_tab(RailTab::Portrait);
                                    self.show_preset_panel = true;
                                } else {
                                    self.show_preset_panel = !self.show_preset_panel;
                                }
                            }
                        });
                    });
                let cur_rect = frame_resp.response.rect;
                let prev = ctx.data(|d| d.get_temp::<Rect>(rect_id));
                if prev != Some(cur_rect) {
                    ctx.data_mut(|d| d.insert_temp(rect_id, cur_rect));
                    ctx.request_repaint();
                }
            });
    }

    // -----------------------------------------------------------------------
    // Global Shortcuts & Drag-and-Drop
    // -----------------------------------------------------------------------

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let mut dropped = ctx.input(|i| i.raw.dropped_files.clone());
        dropped.retain(|file| {
            if let Some(path) = file.path.as_deref().filter(|path|lumacore::framepick::is_manifest(path)) {
                self.open_framepick_manifest(path);
                false
            } else { true }
        });
        if dropped.is_empty() {
            return;
        }
        if self.subscription.accept_drop(ctx,&dropped) {return;}
        let pointer = ctx.pointer_latest_pos().or_else(|| ctx.pointer_hover_pos());
        let drop_on_ai = self.show_ai_controls
            && self
                .ai_dialog_rect
                .map(|r| pointer.map_or(false, |p| r.contains(p)))
                .unwrap_or(false);

        let mut images = Vec::new();
        for f in dropped {
            let Some(path) = f.path else { continue };
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(ext.as_str(),"xmp"|"acr"){
                self.read_sidecar(&path);
            } else if matches!(ext.as_str(),"lrcat"|"lumalib"){
                self.open_lr_catalog(path);
            } else if ext == "cube" {
                self.load_cube_file(&path);
            } else if ext == "json" {
                if !self.open_project_file(&path) {
                    self.import_user_preset_file(&path);
                }
            } else if drop_on_ai {
                self.load_ai_reference_file(&path);
                return;
            } else {
                images.push(path);
            }
        }
        if !images.is_empty() {
            self.loader.submit(images);
        }
    }

    /// Enables smooth 5px border & corner resizing when running in frameless custom-chrome mode.
    fn handle_frameless_resize(ctx: &egui::Context) {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if maximized {
            return;
        }
        let Some(pos) = ctx.pointer_hover_pos() else { return };
        let screen = ctx.screen_rect();
        let edge = 5.0;
        let left = (pos.x - screen.left()).abs() <= edge;
        let right = (screen.right() - pos.x).abs() <= edge;
        let top = (pos.y - screen.top()).abs() <= edge;
        let bottom = (screen.bottom() - pos.y).abs() <= edge;
        let dir = match (left, right, top, bottom) {
            (true, false, true, false) => Some((egui::ResizeDirection::NorthWest, egui::CursorIcon::ResizeNwSe)),
            (false, true, true, false) => Some((egui::ResizeDirection::NorthEast, egui::CursorIcon::ResizeNeSw)),
            (true, false, false, true) => Some((egui::ResizeDirection::SouthWest, egui::CursorIcon::ResizeNeSw)),
            (false, true, false, true) => Some((egui::ResizeDirection::SouthEast, egui::CursorIcon::ResizeNwSe)),
            (true, false, false, false) => Some((egui::ResizeDirection::West, egui::CursorIcon::ResizeHorizontal)),
            (false, true, false, false) => Some((egui::ResizeDirection::East, egui::CursorIcon::ResizeHorizontal)),
            (false, false, true, false) => Some((egui::ResizeDirection::North, egui::CursorIcon::ResizeVertical)),
            (false, false, false, true) => Some((egui::ResizeDirection::South, egui::CursorIcon::ResizeVertical)),
            _ => None,
        };
        if let Some((resize_dir, cursor)) = dir {
            ctx.set_cursor_icon(cursor);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(resize_dir));
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let text_focused = ctx.wants_keyboard_input()
            || self.ai_prompt_focused
            || self.panel_search_focused
            || self.save_preset_dialog.is_some();
        if text_focused {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::H)) {
            self.set_rail_tab(RailTab::History);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::O)) {
            self.open_dialog();
        }
        if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::A)) && self.photo().is_some() {
            self.set_rail_tab(RailTab::Color);
            self.panel_query.clear();
            self.brush_mode = false;
            self.face_select_mode = false;
            self.anchor_mode = false;
            self.show_original = false;
            self.split_ab = false;
            self.moving_layer = None;
            self.focus_group = Some(lumacore::groups::LOCAL_ADJUSTMENTS);
            self.focus_frames = 6;
            self.status = "选区点修 · 选择区域后调色、消除、换景或添加特效".into();
        }
        let (undo, redo, sel_all, copy, paste, save, zoom_in, zoom_out, zoom_fit, left, right, esc, br_dec, br_inc) =
            ctx.input(|i| {
                let ctrl = i.modifiers.ctrl || i.modifiers.command;
                (
                    ctrl && i.key_pressed(egui::Key::Z) && !i.modifiers.shift,
                    ctrl && (i.key_pressed(egui::Key::Y) || (i.key_pressed(egui::Key::Z) && i.modifiers.shift)),
                    ctrl && i.key_pressed(egui::Key::A),
                    ctrl && i.key_pressed(egui::Key::C),
                    ctrl && i.key_pressed(egui::Key::V),
                    ctrl && i.key_pressed(egui::Key::S),
                    ctrl && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)),
                    ctrl && i.key_pressed(egui::Key::Minus),
                    ctrl && i.key_pressed(egui::Key::Num0),
                    i.key_pressed(egui::Key::ArrowLeft),
                    i.key_pressed(egui::Key::ArrowRight),
                    i.key_pressed(egui::Key::Escape),
                    i.key_pressed(egui::Key::OpenBracket),
                    i.key_pressed(egui::Key::CloseBracket),
                )
            });

        self.repair_shortcuts(ctx, br_dec, br_inc);
        if undo {
            self.do_undo();
        }
        if redo {
            self.do_redo();
        }
        if sel_all {
            self.select_all_visible();
        }
        if copy {
            self.copy_params();
        }
        if paste {
            self.paste_params();
        }
        if save {
            self.save_project_dialog();
        }
        if zoom_in {
            self.zoom = (self.zoom * 1.25).clamp(0.1, 12.0);
        }
        if zoom_out {
            self.zoom = (self.zoom / 1.25).clamp(0.1, 12.0);
        }
        if zoom_fit {
            self.zoom = 1.0;
            self.pan = Vec2::ZERO;
        }
        if left {
            self.step_photo(-1);
        }
        if right {
            self.step_photo(1);
        }
        if self.brush_mode {
            if br_dec {
                self.brush_radius = (self.brush_radius - 0.02).clamp(0.02, 0.40);
                self.status = format!("液化笔刷半径：{:.0}%", self.brush_radius * 100.0);
            }
            if br_inc {
                self.brush_radius = (self.brush_radius + 0.02).clamp(0.02, 0.40);
                self.status = format!("液化笔刷半径：{:.0}%", self.brush_radius * 100.0);
            }
        }
        if esc {
            if self.moving_layer.take().is_some() {
                self.status="已完成图层移动".into();
            } else if self.lens_focus_photo.take().is_some() {
                self.status="已退出焦点选择".into();
            } else if self.repair.active {
                self.repair.stop();
                self.status = "已退出修复画笔".into();
            } else if self.face_select_mode {
                self.face_select_mode = false;
                self.status = "已退出选择人脸模式".into();
            } else if self.anchor_mode {
                self.anchor_mode = false;
                self.anchor_points.clear();
                self.status = "已取消锚点标注".into();
            } else if self.crop_overlay {
                if let Some(prev) = self.crop_before_edit.take() {
                    self.edit_current("取消裁切", true, |p| p.crop = prev);
                }
                self.crop_overlay = false;
                self.status = "已退出裁切框".into();
            } else if self.brush_mode {
                self.brush_mode = false;
                self.status = "已退出液化笔刷".into();
            } else if !self.selected.is_empty() {
                self.selected.clear();
                self.status = "已取消多选".into();
            }
        }
    }

    // -----------------------------------------------------------------------
    // Main Frame Tick
    // -----------------------------------------------------------------------

    fn tick(&mut self, ctx: &egui::Context) {
        if ctx.input(|i|i.viewport().close_requested()) && self.delivery.as_ref().is_some_and(|d|d.writing()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status="正在写入交付文件，请先停止或等待交付完成".into();
        }
        if !self.started {
            self.started = true;
            theme::apply_theme(ctx, self.theme_mode);
            self.log_line(format!("第一帧：{} 张图", self.photos.len()));
            if let Some(path) = self.auto_export.clone() {
                if !self.photos.is_empty() {
                    if let Some(job) = self.export_job(0, path) {
                        self.exporter.submit(vec![job]);
                        self.closing_after_auto_export = self.quit_after_export;
                    }
                }
            }
        }

        self.hover_preview_seen_this_frame = false;
        self.preset_covers.ensure_loaded(ctx);
        Self::handle_frameless_resize(ctx);
        self.handle_dropped_files(ctx);
        self.loader_poll();
        if !self.closing_after_auto_export { self.pro_tick(ctx); self.raw_tick(ctx); }
        self.lab_tick(ctx);
        self.poll_studio(ctx);
        if let Some(rx)=self.psd_import.take() {
            match rx.try_recv() {
                Ok(Ok(project))=>{
                    if self.open_project_file(&project) {
                        self.set_rail_tab(RailTab::Color);
                        self.focus_group=Some(23);
                        self.focus_frames=6;
                    }
                }
                Ok(Err(e))=>self.note(e),
                Err(std::sync::mpsc::TryRecvError::Empty)=>{
                    self.psd_import=Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected)=>self.note("PSD 图层提取中断".into()),
            }
        }
        self.poll_folder();
        self.export_poll(ctx);
        self.export_marks_poll();
        self.anchor_poll();
        self.face_poll();
        self.faces_poll();
        self.poll_meter(ctx);
        self.autosave_tick();
        if !self.lab.open && self.series.is_none() && self.delivery.is_none() && self.culling.is_none() && self.face_sync.is_none() && !self.subscription.open && self.light_review.is_none() {
            self.handle_shortcuts(ctx);
        }
        self.preview_poll(ctx);
        self.preset_thumbs_poll(ctx);
        self.poll_looks(ctx);
        self.ai_poll();
        self.ai_models_poll();

        let pal = theme::palette(self.theme_mode);
        let mut toggle_theme_req = false;

        // One centerline for the draggable title, project commands and window controls.
        egui::TopBottomPanel::top("workspace-header")
            .frame(
                egui::Frame::new()
                    .fill(pal.chrome_bg)
                    .inner_margin(egui::Margin::symmetric(theme::PANEL_INSET, 8)),
            )
            .show(ctx, |ui| {
                let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                ui.horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = theme::CONTROL_H;
                    ui.spacing_mut().item_spacing.x = theme::GAP;
                    // Brand Identity (draggable titlebar region)
                    let brand_resp = ui
                        .horizontal(|ui| {
                            let (mark, _) = ui.allocate_exact_size(Vec2::splat(theme::CONTROL_H), Sense::hover());
                            let icon = self.brand_icon.get_or_insert_with(|| {
                                let data = app_icon();
                                let size = [data.width as usize, data.height as usize];
                                let image = egui::ColorImage::from_rgba_unmultiplied(size, &data.rgba);
                                ctx.load_texture("lumaisle", image, egui::TextureOptions::LINEAR)
                            });
                            ui.painter().image(icon.id(), mark, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                            ui.add_space(2.0);
                            let name = ui.painter().layout_no_wrap(
                                "光屿修图".into(), egui::FontId::proportional(15.0), pal.text_primary,
                            );
                            let (bounds, _) = ui.allocate_exact_size(name.size(), Sense::hover());
                            // The CJK glyphs sit one physical pixel below the icon's optical center.
                            let offset = Vec2::new(0.0, ui.ctx().pixels_per_point().recip());
                            ui.painter().galley(bounds.min - offset, name, pal.text_primary);
                            if ctx.screen_rect().width() >= 1000.0 {
                                ui.label(egui::RichText::new("LumaIsle").size(11.0).color(pal.text_muted));
                            }
                        })
                        .response
                        .interact(Sense::click_and_drag());
                    if brand_resp.drag_started_by(egui::PointerButton::Primary) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                    if brand_resp.double_clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                    }

                    ui.add_space(8.0);
                    ui.separator();
                    if action_button(ui, Icon::FolderOpen, if ctx.screen_rect().width()<980. {"打开"}else{"打开工程"}, false, true)
                        .on_hover_text("打开 .json 工程或参数文件")
                        .clicked()
                    {
                        self.open_project_dialog();
                    }
                    if action_button(ui, Icon::FolderOpen, if ctx.screen_rect().width()<1160. {"拾帧"}else{"拾帧清单"}, false, true)
                        .on_hover_text("打开 Framepick .framepick.json 选片清单")
                        .clicked()
                    {
                        self.open_framepick_dialog();
                    }
                    if action_button(ui, Icon::Save, if ctx.screen_rect().width()<980. {"保存"}else{"保存工程"}, false, self.photo().is_some())
                        .on_hover_text("保存为 .json 工程文件（Ctrl+S）")
                        .clicked()
                    {
                        self.save_project_dialog();
                    }

                    if ctx.screen_rect().width()>=1110. && ui.button("摄影工具").on_hover_text("合成、打印、旁车、目录和联机拍摄").clicked() {
                        self.lab.open=true;
                    }
                    let (can_undo, can_redo, undo_label, redo_label) = self
                        .photo()
                        .map(|p| {
                            (
                                p.history.can_undo(),
                                p.history.can_redo(),
                                p.history.undo_label().unwrap_or("").to_string(),
                                p.history.redo_label().unwrap_or("").to_string(),
                            )
                        })
                        .unwrap_or((false, false, String::new(), String::new()));
                    let undo_tip = if undo_label.is_empty() {
                        "撤销 (Ctrl+Z)".into()
                    } else {
                        format!("撤销：{undo_label} (Ctrl+Z)")
                    };
                    let redo_tip = if redo_label.is_empty() {
                        "重做 (Ctrl+Y)".into()
                    } else {
                        format!("重做：{redo_label} (Ctrl+Y)")
                    };
                    if widgets::toolbar_icon_button(ui, Icon::Undo, &undo_tip, false, can_undo).clicked() {
                        self.do_undo();
                    }
                    if widgets::toolbar_icon_button(ui, Icon::Redo, &redo_tip, false, can_redo).clicked() {
                        self.do_redo();
                    }

                    // Right-aligned actions + 1-click Liquid Glass theme toggle + window controls
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = theme::GAP;

                        // Close button (red hover fill)
                        let (cl_rect, cl_resp) = ui.allocate_exact_size(Vec2::splat(theme::CONTROL_H), Sense::click());
                        if cl_resp.hovered() {
                            ui.painter().rect_filled(cl_rect, theme::RADIUS, Color32::from_rgb(220, 62, 62));
                        }
                        theme::draw_icon(
                            ui.painter(),
                            cl_rect.center(),
                            11.5,
                            Icon::Close,
                            if cl_resp.hovered() { Color32::WHITE } else { pal.text_secondary },
                        );
                        if cl_resp.on_hover_text("关闭窗口").clicked() {
                            if self.delivery.as_ref().is_some_and(|d|d.writing()){
                                self.status="正在写入交付文件，请先停止或等待交付完成".into();
                            } else {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        }

                        // Maximize / Restore button
                        let (mx_rect, mx_resp) = ui.allocate_exact_size(Vec2::splat(theme::CONTROL_H), Sense::click());
                        if mx_resp.hovered() {
                            ui.painter().rect_filled(mx_rect, theme::RADIUS, pal.glass_card_hover);
                        }
                        theme::draw_icon(
                            ui.painter(),
                            mx_rect.center(),
                            11.5,
                            if maximized { Icon::RestoreWindow } else { Icon::Maximize },
                            if mx_resp.hovered() { pal.text_primary } else { pal.text_secondary },
                        );
                        if mx_resp.on_hover_text(if maximized { "还原窗口" } else { "最大化窗口" }).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                        }

                        // Minimize button
                        let (mn_rect, mn_resp) = ui.allocate_exact_size(Vec2::splat(theme::CONTROL_H), Sense::click());
                        if mn_resp.hovered() {
                            ui.painter().rect_filled(mn_rect, theme::RADIUS, pal.glass_card_hover);
                        }
                        theme::draw_icon(
                            ui.painter(),
                            mn_rect.center(),
                            11.5,
                            Icon::Minimize,
                            if mn_resp.hovered() { pal.text_primary } else { pal.text_secondary },
                        );
                        if mn_resp.on_hover_text("最小化").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }

                        ui.separator();

                        let reviewing = self.show_ai_controls && self.ai_pending.as_ref()
                            .is_some_and(|p| self.photo().is_some_and(|photo| p.belongs_to(photo.id)));
                        let can_export = self.photo().is_some() && !reviewing;
                        let size = self.current_export_size(false);
                        let label = match &size {
                            Ok(s) if ctx.screen_rect().width() >= 1040. => format!("导出  {}×{}", s.output.0, s.output.1),
                            Err(_) if can_export => "检查尺寸".to_owned(),
                            _ => "导出图片".to_owned(),
                        };
                        let hint = size.map(|s| self.export_summary(s)).unwrap_or_else(|err| err);
                        if action_button(ui, Icon::TaskQueue, &label, true, can_export).on_hover_text(hint)
                            .on_disabled_hover_text(if reviewing { "请先应用或放弃试修，再导出照片" } else { "请先导入照片" }).clicked() {
                            self.export_dialog();
                        }

                        if widgets::toolbar_icon_button(
                            ui, Icon::Settings, "设置 · 监看文件夹、导出、水印与预览", self.show_settings_window, true,
                        ).clicked() {
                            self.show_settings_window = !self.show_settings_window;
                        }

                        // Task Center button with live export progress badge
                        let ep = self.exporter.progress();
                        let task_label = if ep.active {
                            format!("导出 {}/{}", ep.done, ep.total)
                        } else if !ep.failures.is_empty() {
                            format!("任务 · 失败{}", ep.failures.len())
                        } else if ep.done > 0 {
                            format!("任务 · 完成{}", ep.succeeded)
                        } else {
                            "任务".to_string()
                        };
                        let task_fg = if ep.active {
                            pal.accent_hover
                        } else if !ep.failures.is_empty() {
                            pal.status_err
                        } else {
                            pal.text_primary
                        };
                        let task_btn = egui::Button::new(egui::RichText::new(task_label).size(12.0).color(task_fg))
                            .frame(self.show_task_center || ep.active)
                            .min_size(Vec2::new(44.0, theme::CONTROL_H));
                        if ui.add(task_btn).on_hover_text("打开导出与批量任务中心").clicked() {
                            self.show_task_center = !self.show_task_center;
                        }

                        let sub_label=if ctx.screen_rect().width()>=1010. {"订阅修图"} else {"订阅"};
                        if ui.add(egui::Button::new(egui::RichText::new(sub_label).strong().color(pal.accent_hover))
                            .selected(self.subscription.open)
                            .corner_radius(theme::RADIUS)
                            .min_size(Vec2::new(40.,theme::CONTROL_H)))
                            .on_hover_text("ChatGPT / Gemini · 整图、选区与扩图").clicked() {
                            self.subscription.open=!self.subscription.open;
                        }
                        let ai_fg = if self.show_ai_controls { Color32::WHITE } else { pal.accent_hover };
                        let ai_fill = if self.show_ai_controls { pal.accent } else { pal.accent_glass };
                        if ui
                            .add(egui::Button::new(egui::RichText::new("AI 修图").strong().color(ai_fg))
                                .fill(ai_fill).corner_radius(theme::RADIUS)
                                .min_size(Vec2::new(68.0, theme::CONTROL_H)))
                            .on_hover_text("打开 AI 修图助手（支持拖入参考图仿修、多模型切换与单项还原）")
                            .clicked()
                        {
                            self.show_ai_controls = !self.show_ai_controls;
                        }

                        // 1-click Liquid Glass Atmosphere Toggle (Luminous Glass <-> Glacier Daylight Glass)
                        let (theme_icon, theme_tip) = match self.theme_mode {
                            ThemeMode::LuminousGlass => (Icon::Sun, "切换到浅色主题"),
                            ThemeMode::GlacierLight => (Icon::Moon, "切换到深色主题"),
                        };
                        if widgets::toolbar_icon_button(ui, theme_icon, theme_tip, false, true).clicked() {
                            toggle_theme_req = true;
                        }

                        // Flexible middle titlebar drag area (drag to move, double-click to maximize)
                        let drag_w = ui.available_width().max(8.0);
                        let (_, drag_resp) = ui.allocate_exact_size(Vec2::new(drag_w, theme::CONTROL_H), Sense::click_and_drag());
                        if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                        }
                        if drag_resp.double_clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                        }
                    });
                });
            });

        if toggle_theme_req {
            self.set_theme_mode(ctx, self.theme_mode.toggle());
        }

        // A centered 44-point target with six points of padding on both sides.
        egui::SidePanel::right("workspace-rail")
            .exact_width(56.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(pal.chrome_bg)
                    .inner_margin(egui::Margin::symmetric(6, theme::PANEL_TOP)),
            )
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = theme::GAP;
                    const RAIL_ITEMS: &[(Icon, &str, &str, RailTab)] = &[
                        (Icon::Color, "色彩", "色彩调整（直方图 / 基础 / 曲线 / HSL / 颜色分级 / 细节 / 效果 / 校准）", RailTab::Color),
                        (Icon::Filter, "滤镜", "滤镜列表（3D LUT）", RailTab::Filters),
                        (Icon::AiMagic, "候选", "智能候选、个人偏好与局部锁定", RailTab::Looks),
                        (Icon::Portrait, "人像", "人像处理（祛瑕疵 / 皮肤 / 五官 / 美型 / 眼神 / 妆容 / 头发）", RailTab::Portrait),
                        (Icon::Background, "背景", "背景编辑（证件照换底色 / 祛除背景瑕疵）", RailTab::Background),
                        (Icon::Cloth, "衣服", "衣服美化（祛瑕疵 / 平滑 / 质感 / 去褶皱）", RailTab::Cloth),
                        (Icon::Repair, "修复", "污点修复 (J) / 取样修补 (Shift+J) / 仿制图章 (S) / 智能消除", RailTab::Repair),
                        (Icon::Crop, "裁切", "裁切工具（比例 / 证件照尺寸 / 自定义 / 旋转翻转）", RailTab::Crop),
                        (Icon::History, "历史", "编辑历史和命名版本（Ctrl+H）", RailTab::History),
                        (Icon::Packs, "扩展", "扩展包与导出设置", RailTab::Packs),
                    ];
                    let slots = (RAIL_ITEMS.len() + 2) as f32;
                    let gap = ((ui.available_height() - slots * 44.0) / slots).clamp(0.0, theme::GAP);
                    ui.spacing_mut().item_spacing.y = gap;
                    for &(icon, short, hint, tab) in RAIL_ITEMS {
                        if widgets::rail_icon_button(ui, icon, short, hint, self.rail_tab == tab).clicked() {
                            self.set_rail_tab(tab);
                        }
                    }

                    // Leave room for every visible shortcut, including on small windows.
                    let avail = ui.available_height();
                    let show_ai=avail>=3.*(44.+gap);
                    let buttons=if show_ai{3.}else{2.};
                    ui.add_space((avail-buttons*(44.+gap)).max(0.));
                    if widgets::rail_icon_button(ui, Icon::FolderOpen, "摄影", "合成 · 打印 · 旁车 · 目录 · 联机", self.lab.open).clicked(){self.lab.open=!self.lab.open;}
                    if show_ai && widgets::rail_icon_button(ui, Icon::AiMagic, "AI", "打开/关闭 AI 指令栏", self.show_ai_controls).clicked() {
                        self.show_ai_controls = !self.show_ai_controls;
                    }
                    if widgets::rail_icon_button(ui, Icon::SavePreset, "存预设", "保存当前参数为我的预设", self.save_preset_dialog.is_some()).clicked() {
                        if self.photo().is_some() {
                            self.save_preset_dialog = Some(format!("自定义预设 {}", self.user_presets.presets.len() + 1));
                        } else {
                            self.status = "请先导入图片再保存预设".into();
                        }
                    }
                });
            });

        let trial = self.show_ai_controls && self.ai_pending.is_some() && !self.subscription.open;
        if trial {
            self.trial_panel(ctx);
        } else {
            // 4. Right Parameter Panel (318px default, resizable 260..420)
            egui::SidePanel::right("params")
                .resizable(true)
                .default_width(318.0)
                .width_range(260.0..=420.0)
                .frame(
                    egui::Frame::new()
                        .fill(pal.panel_bg)
                        .inner_margin(egui::Margin::symmetric(theme::PANEL_INSET, theme::PANEL_TOP)),
                )
                .show(ctx, |ui| {
                    self.sidebar(ui);
                });

            // Dock both sidebars to the same top and bottom edges.
            if self.rail_tab == RailTab::Portrait && self.show_preset_panel && ctx.screen_rect().width() >= 1120.0 {
                egui::SidePanel::right("workspace-preset-panel")
                    .exact_width(228.0)
                    .resizable(false)
                    .frame(
                        egui::Frame::new()
                            .fill(pal.panel_bg)
                            .inner_margin(egui::Margin::symmetric(theme::PANEL_INSET, theme::PANEL_TOP)),
                    )
                    .show(ctx, |ui| self.workspace_presets(ui));
            }
        }
        // Keep the filmstrip within the canvas column.
        egui::TopBottomPanel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(pal.chrome_bg)
                    .inner_margin(egui::Margin::symmetric(theme::PANEL_INSET, 8)),
            )
            .show(ctx, |ui| {
                let filmstrip = self.show_filmstrip && !self.photos.is_empty() && !trial;
                let rate_in_footer = filmstrip && ui.available_width() >= 640.0;
                if filmstrip {
                    self.filmstrip_dock(ui);
                    ui.separator();
                }
                ui.horizontal(|ui| {
                    if rate_in_footer {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        self.filmstrip_curation_controls(ui, false);
                        ui.separator();
                    }
                    let progress = (self.loading.1 > 0)
                        .then(|| format!("正在载入 {} / {} …", self.loading.0, self.loading.1));
                    let status = progress.as_deref().unwrap_or(if self.status.is_empty() { "已就绪" } else { &self.status });
                    let short = ["已打开 ", "已载入工程："].iter().find_map(|prefix| {
                        let name = Path::new(status.strip_prefix(prefix)?).file_name()?;
                        Some(format!("{prefix}{}", name.to_string_lossy()))
                    });
                    let width = (ui.available_width() - if self.show_filmstrip { 156.0 } else { 242.0 }).max(60.0);
                    ui.allocate_ui_with_layout(Vec2::new(width, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let text = egui::RichText::new(short.as_deref().unwrap_or(status)).size(11.0).color(pal.text_secondary);
                        ui.add(egui::Label::new(text).truncate()).on_hover_text(status);
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !self.show_filmstrip && !self.photos.is_empty() && ui.small_button("显示选片栏").clicked() {
                            self.show_filmstrip = true;
                        }
                        let has_photo_error = self.photo().and_then(|p| p.last_error.as_ref()).is_some();
                        match (self.preview.queue_state(), self.preview.status(), has_photo_error) {
                            (QueueState::Stopped, _, _) => {
                                ui.colored_label(pal.status_err, "预览线程已停止");
                            }
                            (_, PreviewStatus::Failed { .. }, _) | (_, _, true) => {
                                ui.colored_label(pal.status_err, "预览失败");
                            }
                            (QueueState::RunningWithPending, _, _) => {
                                ui.label(egui::RichText::new("预览渲染中（已合并）").size(10.5).color(pal.text_muted));
                                ui.spinner();
                            }
                            (QueueState::Running, _, _) => {
                                ui.label(egui::RichText::new("预览渲染中…").size(10.5).color(pal.text_muted));
                                ui.spinner();
                            }
                            (QueueState::Empty, _, _) => {
                                if self.photo().is_some() {
                                    ui.label(egui::RichText::new("预览就绪").size(11.0).color(pal.text_secondary));
                                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
                                    ui.painter().circle_filled(dot.center(), 2.7, pal.status_ok);
                                }
                            }
                        }
                    });
                });
            });

        // 7. Central Canvas
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.canvas_bottom))
            .show(ctx, |ui| {
                if !trial || !self.trial_canvas(ui) { self.canvas(ui); }
            });

        // Floating windows & popovers
        self.task_center_window(ctx);
        if !trial { self.ai_dialog_window(ctx); }
        self.subscription_window(ctx);
        self.settings_window(ctx);
        self.save_preset_modal(ctx);
        self.face_sync_dialog(ctx);
        self.light_review_window(ctx);
        if let Some(next) = self.culling_dialog(ctx) {
            if self.current != next {
                self.switch_to(next, (self.current < self.photos.len()).then_some(self.current));
            }
            self.reveal_current_thumb = true;
        }

        // Finalize hover preview timer, schedule background preset thumbs & latest preview render
        self.series_window(ctx);
        self.delivery_window(ctx);
        self.photo_lab(ctx);
        self.update_hover_preview_timer(ctx);
        self.preset_thumbs_schedule();
        self.preview_schedule();

        // Native GPU framebuffer screenshot hook (--screenshot)
        if let Some(target_path) = self.auto_screenshot.clone() {
            let captured = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(Arc::clone(image)),
                    _ => None,
                })
            });
            if let Some(image) = captured {
                let [w, h] = image.size;
                let mut data = Vec::with_capacity(w * h * 3);
                for px in &image.pixels {
                    data.push(px.r() as f32 / 255.0);
                    data.push(px.g() as f32 / 255.0);
                    data.push(px.b() as f32 / 255.0);
                }
                let img_f = ImageF::from_vec(w, h, data);
                if let Some(parent) = target_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let settings = ExportSettings { format: Format::Png, ..Default::default() };
                let captured = io::encode(&img_f, &settings, None).and_then(|bytes| batch::write_file(&target_path, &bytes));
                let _ = self.auto_capture_result.set(captured.clone());
                match captured {
                    Ok(()) => self.note(format!("已保存窗口截图：{} ({w}x{h})", target_path.display())),
                    Err(e) => self.note(format!("窗口截图失败：{e}")),
                }
                self.auto_screenshot = None;
                if self.quit_after_export && self.auto_export.is_none() {
                    self.closing = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            } else if !self.screenshot_requested {
                let ready = self.pending_manifests == 0 && self.photo().map_or(true, |p| !p.raw_pending() && p.texture.is_some() && !p.is_render_pending(self.working_px))
                    && !self.subscription.busy() && !self.ai_running() && !self.light_review_busy()
                    && !self.culling.as_ref().is_some_and(|review| review.busy())
                    && !self.delivery.as_ref().is_some_and(|review| review.busy());
                let thumbs_ready = if trial { self.ai_pending.as_ref().is_none_or(|p| p.thumbs.is_some()) || self.screenshot_wait_frames >= 60 }
                else if self.rail_tab == RailTab::Looks && self.photo().is_some() {
                    self.looks.settled() || self.screenshot_wait_frames >= 600
                } else if self.rail_tab == RailTab::Portrait
                    && self.show_preset_panel
                    && self.preset_use_live_thumbs
                    && self.photo().is_some()
                {
                    self.preset_thumbs.len() > self.catalog.presets.len() || self.screenshot_wait_frames >= 60
                } else if self.rail_tab==RailTab::Filters&&self.photo().is_some(){
                    self.preset_thumbs.keys().filter(|s|s.starts_with("lut:")).count()>self.catalog.luts.len()||self.screenshot_wait_frames>=180
                } else {
                    true
                };
                if ready {
                    self.screenshot_wait_frames = self.screenshot_wait_frames.saturating_add(1);
                    if self.screenshot_wait_frames >= 6 && thumbs_ready {
                        self.screenshot_requested = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
                    }
                }
                ctx.request_repaint();
            } else {
                ctx.request_repaint();
            }
        }

        if self.focus_group.is_some() && self.focus_frames > 0 {
            self.focus_frames -= 1;
            ctx.request_repaint();
        }
        if let Some(dirty) = self.autosave_dirty_at.filter(|_| !self.quit_after_export && !self.closing) {
            ctx.request_repaint_after(Duration::from_secs(2).saturating_sub(dirty.elapsed()));
        }
        if let Some(last_edit) = self.last_edit_at {
            ctx.request_repaint_after(PREVIEW_SETTLE.saturating_sub(last_edit.elapsed()));
        }
        if self.preview.is_busy() || self.faces_task.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if self.ai_running() || self.ai_models_task.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    fn shutdown(&mut self) {
        self.closing = true;
        self.studio.stop();
        self.subscription.stop();
        self.flush_autosave();
        self.preset_thumbs_worker.shutdown();
        self.exporter.shutdown();
        self.folder_watch.stop();
        self.loader.shutdown();
        self.preview.shutdown();
        let m = self.preview.metrics();
        self.note(format!(
            "预览退出统计：提交 {}，合并 {}，执行 {}，丢弃过期 {}，错误 {}",
            m.submitted, m.coalesced, m.executed, m.stale_dropped, m.errors
        ));
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        // Do not let a parked cursor trigger preset previews or tooltips in unattended captures.
        if self.quit_after_export && self.auto_screenshot.is_some() {
            input.events.retain(|event| !matches!(event,
                egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. }
            ));
        }
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.monitor_update(ctx,frame);
        self.tick(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown();
    }
}

fn app_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/lumaisle.png"))
        .expect("embedded LumaIsle icon")
}

/// Opens the window and returns when it closes. `log` receives one line per step.
pub fn run(args: &GuiArgs, log: &mut dyn FnMut(String)) -> Result<(), String> {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let mut app = App::new(args, lines.clone());
    if args.export.is_some() && (app.auto_export.is_none() || app.photo().is_none()) {
        if let Ok(lines) = lines.lock() {
            for line in lines.iter() {
                log(line.clone());
            }
        }
        return Err("无法自动导出，请检查输入图片及参数文件".into());
    }
    let export_result = Arc::clone(&app.auto_export_result);
    let capture_result = Arc::clone(&app.auto_capture_result);
    app.live = args.report.as_ref().map(|p| p.with_extension("live.txt"));
    app.log_line("准备创建窗口".to_string());
    let win_w = args.window_width.unwrap_or(1440.0).max(900.0);
    let win_h = args.window_height.unwrap_or(900.0).max(600.0);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_decorations(false)
            .with_inner_size([win_w, win_h])
            .with_min_inner_size([900.0, 600.0])
            .with_icon(app_icon())
            .with_title("光屿修图 · LumaIsle"),
        ..Default::default()
    };
    let result = eframe::run_native(
        "光屿修图 · LumaIsle",
        options,
        Box::new(move |cc| {
            app.attach_repaint_context(cc.egui_ctx.clone());
            theme::apply_theme(&cc.egui_ctx, app.theme_mode);
            app.log_line(theme::install_cjk_fonts(&cc.egui_ctx));
            Ok(Box::new(app))
        }),
    );
    if let Ok(lines) = lines.lock() {
        for line in lines.iter() {
            log(line.clone());
        }
    }
    result.map_err(|e| e.to_string())?;
    if args.quit && args.screenshot.is_some() {
        capture_result.get().cloned().unwrap_or_else(|| Err("窗口截图尚未完成，窗口已关闭".into()))?;
    }
    if args.quit && args.export.is_some() {
        return export_result.get().cloned().unwrap_or_else(|| Err("自动导出尚未完成，窗口已关闭".into()));
    }
    Ok(())
}

#[cfg(test)]
#[path = "gui_tests.rs"]
pub(crate) mod tests;
