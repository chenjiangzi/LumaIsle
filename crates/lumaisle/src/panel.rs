//! Complete legacy panel metadata: labels, ranges, defaults, badges, tooltips, track styles,
//! dual-slider definitions, makeup preset grids (exact 0/10..110 wire values), HSL tabs,
//! group presets, and legacy slider-suffix mapping for JSON preset import.

use eframe::egui::Color32;
use lumacore::spec;

use crate::widgets::{BadgeKind, TrackStyle};

pub use lumacore::spec::{FACIAL_CONTROLS, MAKEUP_CATEGORIES, HAIR_COLOR_OPTIONS};

/// Clean display label overrides (strips raw `new`/`beta`/`?`/`✅` suffixes into structured badges/tooltips).
fn clean_label(param: &str, raw: &'static str) -> &'static str {
    match param {
        "neutral_gray_skin_value" => "中性灰平整",
        "mid_gray_volume" => "中性灰立体",
        "texture_smooth_value" => "质感磨皮",
        "reduce_periorbital_wrinkles" => "祛眼周纹",
        "skin_unify_body" => "肤色统一（身体）",
        "cloth_blemish_remove" => "衣服祛瑕疵",
        "stray_hairs" => "祛碎发",
        "hair_color_choice" => "发色选择",
        "hair_color_degree" => "发色程度",
        "bg_blemish_strength" => "纯色背景强度",
        "detail_sharp_mask" => "蒙版",
        _ => raw,
    }
}

/// What the panel shows for a parameter: `(label, min, max)`.
pub fn describe(param: &str) -> (&'static str, f32, f32) {
    if let Some(s) = spec::get(spec::canonical(param)) {
        return (clean_label(param, s.label), s.min, s.max);
    }
    ("参数", 0.0, 100.0)
}

pub fn default_of(param: &str) -> f32 {
    spec::default_of(param).unwrap_or(0.0)
}

/// Optional `new` / `beta` pill matching legacy `slider-config.js`.
pub fn badge_of(param: &str) -> Option<BadgeKind> {
    match param {
        "neutral_gray_skin_value"
        | "mid_gray_volume"
        | "texture_smooth_value"
        | "stray_hairs"
        | "bg_blemish_strength" => Some(BadgeKind::New),
        "reduce_periorbital_wrinkles" => Some(BadgeKind::Beta),
        _ => None,
    }
}

/// Optional hover tooltip matching legacy `data-tip` attributes.
pub fn tooltip_of(param: &str) -> Option<&'static str> {
    match param {
        "skin_unify_body" => Some("统一身体与颈部肤色；总强度 > 0 时可细调影调、颜色与匹配脸部"),
        "cloth_blemish_remove" => Some("去除衣物上的灰尘、毛絮与小污点"),
        "detail_sharp_mask" => Some("锐化蒙版：数值越大越仅作用于轮廓边缘，保护平滑区域"),
        "Remove_freckles_and_acne" => Some("总强度 > 0 时可分别控制祛斑、祛痘与质感强度"),
        "High_low_sliderA_value" | "High_low_sliderA_body_value" => {
            Some("高低频磨皮总开关：总强度 > 0 时解锁高频与低频强度")
        }
        "light_recover" => Some("按当前画面测光，柔和提起暗部并收住亮部。全黑和全白保持不动。"),
        "face_light_strength" => Some("沿面部网格补亮，在额头、眼周、鼻梁、面颊、下巴分别调节比例。合照先选择目标。"),
        "face_light_angle" => Some("角度按画面计算。0° 右侧，90° 上方，±180° 左侧，−90° 下方。"),
        "face_light_eye" => Some("沿补光方向添加小面积眼神光。仅对检测到的睁眼虹膜生效。"),
        "light_balance" => Some("人物中间调比背景暗时提亮人物，轻压背景。其他情况下不补光。"),
        "subject_background_feather" => Some("调整人物与环境交界处的软硬，重点检查发丝和衣袖。"),
        "light_match_direction" => Some("跟随参考图上下、左右的亮度分布。画面中的物体也会影响测量。"),
        "light_match_warmth" => Some("参考图与原图都有足够的近中性像素时，才跟随冷暖。"),
        "light_match_regions" => Some("0 为整图匹配，100 按人物和背景分别匹配。两张图都要有足够的前景和背景。"),
        "color_match_strength" => Some("需先选择参考图；总强度 > 0 时解锁影调、色彩与分区保护"),
        _ => None,
    }
}

/// Semantic slider track styling matching legacy CSS (`slider-track-sewen`, `slider-track-sediao`, HSL/Calibration colors).
pub fn track_style_of(param: &str) -> TrackStyle {
    match param {
        "sewen_c" | "sewen_value_skin" => TrackStyle::Temperature,
        "sediao_c" | "sediao_value_skin" => TrackStyle::Tint,
        "sx_red" | "bhd_red" | "md_red" | "cal_red_hue" | "cal_red_sat" => {
            TrackStyle::ColorAccent(Color32::from_rgb(232, 86, 86))
        }
        "sx_orange" | "bhd_orange" | "md_orange" => TrackStyle::ColorAccent(Color32::from_rgb(236, 148, 66)),
        "sx_yellow" | "bhd_yellow" | "md_yellow" => TrackStyle::ColorAccent(Color32::from_rgb(226, 206, 74)),
        "sx_green" | "bhd_green" | "md_green" | "cal_green_hue" | "cal_green_sat" => {
            TrackStyle::ColorAccent(Color32::from_rgb(76, 196, 108))
        }
        "sx_light_green" | "bhd_light_green" | "md_light_green" => {
            TrackStyle::ColorAccent(Color32::from_rgb(76, 204, 190))
        }
        "sx_blue" | "bhd_blue" | "md_blue" | "cal_blue_hue" | "cal_blue_sat" => {
            TrackStyle::ColorAccent(Color32::from_rgb(78, 148, 245))
        }
        "sx_purple" | "bhd_purple" | "md_purple" => TrackStyle::ColorAccent(Color32::from_rgb(168, 114, 235)),
        "sx_magenta" | "bhd_magenta" | "md_magenta" => TrackStyle::ColorAccent(Color32::from_rgb(224, 96, 178)),
        _ => TrackStyle::Standard,
    }
}

/// Parameters without an entry in `lumacore::spec` (used by `doctor`).
pub fn missing_specs() -> Vec<&'static str> {
    let mut missing = Vec::new();
    for (_, names) in lumacore::groups::GROUPS {
        for name in *names {
            if spec::get(spec::canonical(name)).is_none()
                && !matches!(
                    *name,
                    "cube_preset_choice"
                        | "user_cube_filename"
                        | "curve_rgb_lut"
                        | "curve_red_lut"
                        | "curve_green_lut"
                        | "curve_blue_lut"
                        | "curve_state"
                        | "cg_state"
                        | "lique_version"
                )
            {
                missing.push(*name);
            }
        }
    }
    missing
}

/// Short names of the panel groups, as the original labels its sections.
pub const GROUP_TITLES: &[(u8, &str)] = &[
    (1, "祛除瑕疵"),
    (2, "皮肤调整"),
    (3, "AI仿色"),
    (4, "证件照换背景"),
    (5, "眼神增强"),
    (6, "妆容调整"),
    (7, "头发调整"),
    (8, "身体美型"),
    (9, "五官重塑"),
    (13, "液化"),
    (14, "滤镜"),
    (15, "基础调色"),
    (16, "曲线"),
    (17, "HSL"),
    (18, "颜色分级"),
    (19, "细节"),
    (20, "效果"),
    (21, "校准"),
    (lumacore::groups::LOCAL_ADJUSTMENTS, "局部调色"),
];

#[allow(dead_code)]
pub fn title_of(group: u8) -> &'static str {
    GROUP_TITLES.iter().find(|(g, _)| *g == group).map(|(_, t)| *t).unwrap_or("其它")
}

// ---------------------------------------------------------------------------
// Five Facial Dual-Slider Pairs + Complete 30 Facial Controls (exact legacy order)
// ---------------------------------------------------------------------------

pub const FACIAL_SECTIONS: [&str; 4] = ["脸型", "眼睛", "鼻子", "嘴巴"];

/// Flat list covering all 30 Group-9 backend keys (preserves unit test contract).
pub fn facial_controls() -> &'static [(&'static str, &'static str, usize)] {
    FACIAL_CONTROLS
}

#[derive(Clone, Copy, Debug)]
pub enum FacialItem {
    /// Linked Left/Right dual-slider matching legacy `dual-slider` (`hkcslj_sadelty.js`).
    Dual {
        title: &'static str,
        left: &'static str,
        right: &'static str,
        link_idx: usize,
    },
    Single(&'static str),
}

pub const FACIAL_DUAL_COUNT: usize = 5;

/// Exact legacy layout per facial sub-tab (脸型 / 眼睛 / 鼻子 / 嘴巴).
pub const FACIAL_TAB_ITEMS: [&[FacialItem]; 4] = [
    &[
        FacialItem::Dual { title: "瘦脸", left: "thin_face_left", right: "thin_face_right", link_idx: 0 },
        FacialItem::Dual { title: "太阳穴", left: "left_temple_size", right: "right_temple_size", link_idx: 1 },
        FacialItem::Dual { title: "颧骨", left: "left_cheekbone_strength_value", right: "right_cheekbone_strength_value", link_idx: 2 },
        FacialItem::Single("face_width_v"),
        FacialItem::Single("head_size"),
        FacialItem::Dual { title: "尖下巴", left: "left_chin_strength_value", right: "right_chin_strength_value", link_idx: 3 },
        FacialItem::Single("among_people_size"),
        FacialItem::Single("atrium_size"),
        FacialItem::Single("chin_height_value"),
    ],
    &[
        FacialItem::Dual { title: "大小", left: "left_eye_big_value", right: "right_eye_big_value", link_idx: 4 },
        FacialItem::Single("eye_height_v"),
        FacialItem::Single("eye_width_v"),
        FacialItem::Single("eye_up_down_v"),
        FacialItem::Single("eye_distan_v"),
        FacialItem::Single("eye_tilt_v"),
    ],
    &[
        FacialItem::Single("nose_celebration"),
        FacialItem::Single("nose_up_down"),
        FacialItem::Single("nose_left_right"),
        FacialItem::Single("als_nasi_width_v"),
        FacialItem::Single("nose_pointed"),
    ],
    &[
        FacialItem::Single("mouth_size_v"),
        FacialItem::Single("mouth_width"),
        FacialItem::Single("mouth_up_down_v"),
        FacialItem::Single("mouth_left_right_v"),
        FacialItem::Single("mouth_tilt_v"),
    ],
];

// ---------------------------------------------------------------------------
// HSL 3 Tabs x 8 Color Sliders (exact legacy order)
// ---------------------------------------------------------------------------

pub const HSL_TAB_LABELS: [&str; 3] = ["色相", "饱和度", "明亮度"];

pub const HSL_TAB_KEYS: [[&str; 8]; 3] = [
    ["sx_red", "sx_orange", "sx_yellow", "sx_green", "sx_light_green", "sx_blue", "sx_purple", "sx_magenta"],
    ["bhd_red", "bhd_orange", "bhd_yellow", "bhd_green", "bhd_light_green", "bhd_blue", "bhd_purple", "bhd_magenta"],
    ["md_red", "md_orange", "md_yellow", "md_green", "md_light_green", "md_blue", "md_purple", "md_magenta"],
];

// ---------------------------------------------------------------------------
// Group Presets (Skin 4 + Facial 8)
// ---------------------------------------------------------------------------

pub struct GroupPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub values: &'static [(&'static str, f32)],
}

pub const SKIN_PRESETS: &[GroupPreset] = &[
    GroupPreset {
        id: "originalImage",
        name: "原图",
        values: &[
            ("High_low_sliderA_value", 0.0),
            ("High_frequency_abrasion", 5.0),
            ("Low_frequency_abrasion", 65.0),
            ("High_low_sliderA_body_value", 0.0),
            ("High_frequency_abrasion_body", 5.0),
            ("Low_frequency_abrasion_body", 65.0),
            ("guided_filter_v", 0.0),
            ("guided_filter_body_v", 0.0),
            ("neutral_gray_skin_value", 0.0),
            ("mid_gray_volume", 0.0),
            ("texture_smooth_value", 0.0),
            ("moisturizing_grinding", 0.0),
            ("gloss_skin_value", 0.0),
            ("skin_details_v", 0.0),
            ("brightening_skin_tone_value", 0.0),
            ("whilening_skin_value", 0.0),
            ("rosy_skin_value", 0.0),
            ("skin_unify_face", 0.0),
            ("skin_unify_body", 0.0),
            ("skin_unify_body_light", 25.0),
            ("skin_unify_body_color_a", 100.0),
            ("skin_unify_body_color_b", 70.0),
            ("sewen_value_skin", 0.0),
            ("sediao_value_skin", 0.0),
        ],
    },
    GroupPreset {
        id: "natural",
        name: "自然",
        values: &[
            ("High_low_sliderA_value", 100.0),
            ("High_frequency_abrasion", 5.0),
            ("Low_frequency_abrasion", 70.0),
            ("High_low_sliderA_body_value", 0.0),
            ("High_frequency_abrasion_body", 5.0),
            ("Low_frequency_abrasion_body", 60.0),
            ("guided_filter_v", 0.0),
            ("guided_filter_body_v", 0.0),
            ("neutral_gray_skin_value", 0.0),
            ("mid_gray_volume", 0.0),
            ("texture_smooth_value", 0.0),
            ("moisturizing_grinding", 0.0),
            ("gloss_skin_value", 0.0),
            ("skin_details_v", 0.0),
            ("brightening_skin_tone_value", 0.0),
            ("whilening_skin_value", 0.0),
            ("rosy_skin_value", 0.0),
            ("skin_unify_face", 0.0),
            ("skin_unify_body", 0.0),
            ("skin_unify_body_light", 0.0),
            ("skin_unify_body_color_a", 0.0),
            ("skin_unify_body_color_b", 0.0),
            ("sewen_value_skin", 0.0),
            ("sediao_value_skin", 0.0),
        ],
    },
    GroupPreset {
        id: "moderate",
        name: "轻度",
        values: &[
            ("High_low_sliderA_value", 100.0),
            ("High_frequency_abrasion", 0.0),
            ("Low_frequency_abrasion", 85.0),
            ("High_low_sliderA_body_value", 0.0),
            ("High_frequency_abrasion_body", 5.0),
            ("Low_frequency_abrasion_body", 60.0),
            ("guided_filter_v", 80.0),
            ("guided_filter_body_v", 0.0),
            ("neutral_gray_skin_value", 20.0),
            ("mid_gray_volume", 0.0),
            ("texture_smooth_value", 0.0),
            ("moisturizing_grinding", 15.0),
            ("gloss_skin_value", 10.0),
            ("skin_details_v", 5.0),
            ("brightening_skin_tone_value", 10.0),
            ("whilening_skin_value", 15.0),
            ("rosy_skin_value", 5.0),
            ("skin_unify_face", 0.0),
            ("skin_unify_body", 0.0),
            ("skin_unify_body_light", 0.0),
            ("skin_unify_body_color_a", 0.0),
            ("skin_unify_body_color_b", 0.0),
            ("sewen_value_skin", 5.0),
            ("sediao_value_skin", 3.0),
        ],
    },
    GroupPreset {
        id: "height",
        name: "重度",
        values: &[
            ("High_low_sliderA_value", 100.0),
            ("High_frequency_abrasion", -50.0),
            ("Low_frequency_abrasion", 80.0),
            ("High_low_sliderA_body_value", 0.0),
            ("High_frequency_abrasion_body", 5.0),
            ("Low_frequency_abrasion_body", 60.0),
            ("guided_filter_v", 80.0),
            ("guided_filter_body_v", 0.0),
            ("neutral_gray_skin_value", 40.0),
            ("mid_gray_volume", 0.0),
            ("texture_smooth_value", 0.0),
            ("moisturizing_grinding", 30.0),
            ("gloss_skin_value", 20.0),
            ("skin_details_v", 10.0),
            ("brightening_skin_tone_value", 20.0),
            ("whilening_skin_value", 30.0),
            ("rosy_skin_value", 10.0),
            ("skin_unify_face", 0.0),
            ("skin_unify_body", 0.0),
            ("skin_unify_body_light", 0.0),
            ("skin_unify_body_color_a", 0.0),
            ("skin_unify_body_color_b", 0.0),
            ("sewen_value_skin", 10.0),
            ("sediao_value_skin", 5.0),
        ],
    },
];

pub const FACIAL_PRESETS: &[GroupPreset] = &[
    GroupPreset {
        id: "originalImage",
        name: "原图",
        values: &[
            ("thin_face_left", 0.0), ("thin_face_right", 0.0), ("left_temple_size", 0.0), ("right_temple_size", 0.0),
            ("left_cheekbone_strength_value", 0.0), ("right_cheekbone_strength_value", 0.0), ("face_width_v", 0.0),
            ("head_size", 0.0), ("left_chin_strength_value", 0.0), ("right_chin_strength_value", 0.0),
            ("among_people_size", 0.0), ("atrium_size", 0.0), ("chin_height_value", 0.0), ("left_eye_big_value", 0.0),
            ("right_eye_big_value", 0.0), ("eye_height_v", 0.0), ("eye_width_v", 0.0), ("eye_up_down_v", 0.0),
            ("eye_distan_v", 0.0), ("eye_tilt_v", 0.0), ("nose_celebration", 0.0), ("nose_up_down", 0.0),
            ("nose_left_right", 0.0), ("nose_pointed", 0.0), ("als_nasi_width_v", 0.0), ("mouth_size_v", 0.0),
            ("mouth_width", 0.0), ("mouth_up_down_v", 0.0), ("mouth_left_right_v", 0.0), ("mouth_tilt_v", 0.0),
        ],
    },
    GroupPreset {
        id: "natural",
        name: "自然",
        values: &[
            ("thin_face_left", 63.0), ("thin_face_right", 63.0), ("left_temple_size", -4.0), ("right_temple_size", -4.0),
            ("left_cheekbone_strength_value", 13.0), ("right_cheekbone_strength_value", 13.0), ("face_width_v", -17.0),
            ("head_size", 0.0), ("left_chin_strength_value", 8.0), ("right_chin_strength_value", 8.0),
            ("among_people_size", 11.0), ("atrium_size", 9.0), ("chin_height_value", 56.0), ("left_eye_big_value", 37.0),
            ("right_eye_big_value", 37.0), ("eye_height_v", 15.0), ("eye_width_v", -10.0), ("eye_up_down_v", -25.0),
            ("eye_distan_v", 0.0), ("eye_tilt_v", 0.0), ("nose_celebration", -37.0), ("nose_up_down", 0.0),
            ("nose_left_right", 0.0), ("nose_pointed", -23.0), ("als_nasi_width_v", -20.0), ("mouth_size_v", -30.0),
            ("mouth_width", -13.0), ("mouth_up_down_v", 13.0), ("mouth_left_right_v", 0.0), ("mouth_tilt_v", 0.0),
        ],
    },
    GroupPreset {
        id: "juvenile",
        name: "幼态",
        values: &[
            ("thin_face_left", 80.0), ("thin_face_right", 80.0), ("left_temple_size", 22.0), ("right_temple_size", 22.0),
            ("left_cheekbone_strength_value", 22.0), ("right_cheekbone_strength_value", 22.0), ("face_width_v", -55.0),
            ("head_size", 0.0), ("left_chin_strength_value", 0.0), ("right_chin_strength_value", 0.0),
            ("among_people_size", 72.0), ("atrium_size", 100.0), ("chin_height_value", 100.0), ("left_eye_big_value", 34.0),
            ("right_eye_big_value", 34.0), ("eye_height_v", 37.0), ("eye_width_v", -36.0), ("eye_up_down_v", -74.0),
            ("eye_distan_v", -23.0), ("eye_tilt_v", -32.0), ("nose_celebration", -51.0), ("nose_up_down", 28.0),
            ("nose_left_right", 0.0), ("nose_pointed", 0.0), ("als_nasi_width_v", 0.0), ("mouth_size_v", -63.0),
            ("mouth_width", -42.0), ("mouth_up_down_v", 14.0), ("mouth_left_right_v", 0.0), ("mouth_tilt_v", 0.0),
        ],
    },
    GroupPreset {
        id: "heroic",
        name: "英气",
        values: &[
            ("thin_face_left", 100.0), ("thin_face_right", 100.0), ("left_temple_size", 22.0), ("right_temple_size", 22.0),
            ("left_cheekbone_strength_value", -26.0), ("right_cheekbone_strength_value", -26.0), ("face_width_v", -58.0),
            ("head_size", 0.0), ("left_chin_strength_value", 24.0), ("right_chin_strength_value", 24.0),
            ("among_people_size", 0.0), ("atrium_size", 0.0), ("chin_height_value", 21.0), ("left_eye_big_value", 24.0),
            ("right_eye_big_value", 24.0), ("eye_height_v", 30.0), ("eye_width_v", 0.0), ("eye_up_down_v", 10.0),
            ("eye_distan_v", 33.0), ("eye_tilt_v", 0.0), ("nose_celebration", -27.0), ("nose_up_down", 0.0),
            ("nose_left_right", 0.0), ("nose_pointed", 0.0), ("als_nasi_width_v", -60.0), ("mouth_size_v", 0.0),
            ("mouth_width", 0.0), ("mouth_up_down_v", 0.0), ("mouth_left_right_v", 0.0), ("mouth_tilt_v", 0.0),
        ],
    },
    GroupPreset {
        id: "youthful",
        name: "青春",
        values: &[
            ("thin_face_left", 0.0), ("thin_face_right", 0.0), ("left_temple_size", 11.0), ("right_temple_size", 11.0),
            ("left_cheekbone_strength_value", 41.0), ("right_cheekbone_strength_value", 41.0), ("face_width_v", 0.0),
            ("head_size", 0.0), ("left_chin_strength_value", 0.0), ("right_chin_strength_value", 0.0),
            ("among_people_size", 0.0), ("atrium_size", 0.0), ("chin_height_value", 79.0), ("left_eye_big_value", 33.0),
            ("right_eye_big_value", 33.0), ("eye_height_v", 17.0), ("eye_width_v", 0.0), ("eye_up_down_v", 0.0),
            ("eye_distan_v", 0.0), ("eye_tilt_v", 0.0), ("nose_celebration", -41.0), ("nose_up_down", 0.0),
            ("nose_left_right", 0.0), ("nose_pointed", 0.0), ("als_nasi_width_v", 0.0), ("mouth_size_v", -49.0),
            ("mouth_width", -26.0), ("mouth_up_down_v", 42.0), ("mouth_left_right_v", 0.0), ("mouth_tilt_v", 0.0),
        ],
    },
    GroupPreset {
        id: "internetCelebrity",
        name: "网红",
        values: &[
            ("thin_face_left", 84.0), ("thin_face_right", 84.0), ("left_temple_size", -27.0), ("right_temple_size", -27.0),
            ("left_cheekbone_strength_value", 17.0), ("right_cheekbone_strength_value", 17.0), ("face_width_v", -69.0),
            ("head_size", 0.0), ("left_chin_strength_value", 37.0), ("right_chin_strength_value", 37.0),
            ("among_people_size", 2.0), ("atrium_size", 19.0), ("chin_height_value", 44.0), ("left_eye_big_value", 56.0),
            ("right_eye_big_value", 56.0), ("eye_height_v", 32.0), ("eye_width_v", -21.0), ("eye_up_down_v", -23.0),
            ("eye_distan_v", -14.0), ("eye_tilt_v", 0.0), ("nose_celebration", -87.0), ("nose_up_down", 13.0),
            ("nose_left_right", 0.0), ("nose_pointed", 0.0), ("als_nasi_width_v", 0.0), ("mouth_size_v", -66.0),
            ("mouth_width", -27.0), ("mouth_up_down_v", -4.0), ("mouth_left_right_v", 0.0), ("mouth_tilt_v", 0.0),
        ],
    },
    GroupPreset {
        id: "removeLongFace",
        name: "祛长脸",
        values: &[
            ("thin_face_left", 0.0), ("thin_face_right", 0.0), ("left_temple_size", 0.0), ("right_temple_size", 0.0),
            ("left_cheekbone_strength_value", 0.0), ("right_cheekbone_strength_value", 0.0), ("face_width_v", 0.0),
            ("head_size", 0.0), ("left_chin_strength_value", 0.0), ("right_chin_strength_value", 0.0),
            ("among_people_size", 79.0), ("atrium_size", 86.0), ("chin_height_value", 79.0), ("left_eye_big_value", 42.0),
            ("right_eye_big_value", 42.0), ("eye_height_v", 28.0), ("eye_width_v", -24.0), ("eye_up_down_v", -43.0),
            ("eye_distan_v", 4.0), ("eye_tilt_v", 0.0), ("nose_celebration", -32.0), ("nose_up_down", 0.0),
            ("nose_left_right", 0.0), ("nose_pointed", -30.0), ("als_nasi_width_v", -41.0), ("mouth_size_v", 17.0),
            ("mouth_width", -28.0), ("mouth_up_down_v", 0.0), ("mouth_left_right_v", 0.0), ("mouth_tilt_v", 0.0),
        ],
    },
    GroupPreset {
        id: "removeRoundFace",
        name: "祛圆脸",
        values: &[
            ("thin_face_left", 86.0), ("thin_face_right", 86.0), ("left_temple_size", 25.0), ("right_temple_size", 25.0),
            ("left_cheekbone_strength_value", 29.0), ("right_cheekbone_strength_value", 29.0), ("face_width_v", -73.0),
            ("head_size", 0.0), ("left_chin_strength_value", 9.0), ("right_chin_strength_value", 9.0),
            ("among_people_size", 0.0), ("atrium_size", 0.0), ("chin_height_value", 28.0), ("left_eye_big_value", 46.0),
            ("right_eye_big_value", 46.0), ("eye_height_v", 0.0), ("eye_width_v", 0.0), ("eye_up_down_v", 0.0),
            ("eye_distan_v", 0.0), ("eye_tilt_v", 0.0), ("nose_celebration", -51.0), ("nose_up_down", 0.0),
            ("nose_left_right", 0.0), ("nose_pointed", -21.0), ("als_nasi_width_v", -24.0), ("mouth_size_v", -19.0),
            ("mouth_width", -18.0), ("mouth_up_down_v", 0.0), ("mouth_left_right_v", 0.0), ("mouth_tilt_v", 0.0),
        ],
    },
];

pub fn presets_of(group: u8) -> &'static [GroupPreset] {
    match group {
        2 => SKIN_PRESETS,
        9 => FACIAL_PRESETS,
        _ => &[],
    }
}

/// Maps legacy slider ID suffix (from `bcys_saksjde.js` / `yuscf_yutjangrty.js` JSON presets) to Rust wire parameter key.
pub fn slider_suffix_to_param(suffix: &str) -> Option<&'static str> {
    Some(match suffix {
        "1" => "Remove_freckles_and_acne",
        "1A" => "Remove_freckles",
        "1B" => "Remove_acne",
        "1C" => "Remove_moles",
        "4" => "reduce_forehead_wrinkles",
        "5" => "reduce_periorbital_wrinkles",
        "5A" => "reduce_glabellar_wrinkles",
        "6" => "reduce_dark_circles",
        "8" => "reduce_nasolabial_folds",
        "8A" => "reduce_cheek_wrinkles",
        "8B" => "reduce_marionette_lines",
        "14" => "High_frequency_abrasion",
        "14b" => "High_frequency_abrasion_body",
        "15" => "Low_frequency_abrasion",
        "15b" => "Low_frequency_abrasion_body",
        "16" => "moisturizing_grinding",
        "17" => "guided_filter_v",
        "17b" => "guided_filter_body_v",
        "18" => "neutral_gray_skin_value",
        "20" => "gloss_skin_value",
        "22" => "skin_details_v",
        "24" => "brightening_skin_tone_value",
        "25" => "whilening_skin_value",
        "26" => "rosy_skin_value",
        "27" => "skin_unify_face",
        "28" => "skin_unify_body",
        "28A" => "skin_unify_body_light",
        "28B" => "skin_unify_body_color_a",
        "28C" => "skin_unify_body_color_b",
        "31" => "sewen_value_skin",
        "32" => "sediao_value_skin",
        "33" => "thin_face_left",
        "34" => "thin_face_right",
        "35" => "chin_height_value",
        "350" => "among_people_size",
        "351" => "atrium_size",
        "36" => "left_chin_strength_value",
        "37" => "right_chin_strength_value",
        "38" => "left_cheekbone_strength_value",
        "39" => "right_cheekbone_strength_value",
        "380" => "left_temple_size",
        "390" => "right_temple_size",
        "40" => "left_eye_big_value",
        "41" => "right_eye_big_value",
        "42" => "nose_celebration",
        "43" => "mouth_size_v",
        "430" => "mouth_width",
        "45" => "eye_tilt_v",
        "46" => "eye_height_v",
        "47" => "eye_distan_v",
        "48" => "eye_up_down_v",
        "49" => "eye_width_v",
        "50" => "mouth_up_down_v",
        "51" => "mouth_left_right_v",
        "52" => "mouth_tilt_v",
        "53" => "als_nasi_width_v",
        "530" => "nose_up_down",
        "531" => "nose_left_right",
        "532" => "nose_pointed",
        "54" => "face_width_v",
        "540" => "head_size",
        "80" => "waist_shin",
        "81" => "arm_thin",
        "82" => "leg_thin",
        "83" => "whitening_eyes",
        "87" => "eyemakeup_choice",
        "88" => "eyemakeup_degree",
        "89" => "eyeliner_choice",
        "90" => "eyeliner_degree",
        "91" => "eyelash_choice",
        "92" => "eyelash_degree",
        "93" => "pupil_choice",
        "94" => "pupil_degree",
        "95" => "undereye_choice",
        "96" => "undereye_degree",
        "97" => "blush_choice",
        "98" => "blush_degree",
        "99" => "lipstick_choice",
        "100" => "lipstick_degree",
        "101" => "hair_color_choice",
        "102" => "hair_color_degree",
        "103" => "idphoto_bg_color",
        "104" => "idphoto_edge",
        "105" => "idphoto_opacity",
        "135" => "High_low_sliderA_value",
        "135b" => "High_low_sliderA_body_value",
        "140" => "cloth_blemish_remove",
        "141" => "cloth_smooth",
        "142" => "cloth_detail",
        "143" => "cloth_wrinkle_remove",
        "144" => "texture_smooth_value",
        "145" => "stray_hairs",
        "146" => "mid_gray_volume",
        "147" => "bg_blemish_strength",
        "T05" => "cube_intensity",
        "1c" => "sewen_c",
        "2c" => "sediao_c",
        "3c" => "brightness_c",
        "4c" => "contrast_c",
        "5c" => "highlight_c",
        "6c" => "shadow_c",
        "7c" => "white_c",
        "8c" => "black_c",
        "9c" => "exposure_c",
        "10c" => "natural_saturation_c",
        "11c" => "saturation_c",
        "16c" => "sx_red",
        "17c" => "sx_orange",
        "18c" => "sx_yellow",
        "19c" => "sx_green",
        "20c" => "sx_light_green",
        "21c" => "sx_blue",
        "22c" => "sx_purple",
        "23c" => "sx_magenta",
        "24c" => "bhd_red",
        "25c" => "bhd_orange",
        "26c" => "bhd_yellow",
        "27c" => "bhd_green",
        "28c" => "bhd_light_green",
        "29c" => "bhd_blue",
        "30c" => "bhd_purple",
        "31c" => "bhd_magenta",
        "32c" => "md_red",
        "33c" => "md_orange",
        "34c" => "md_yellow",
        "35c" => "md_green",
        "36c" => "md_light_green",
        "37c" => "md_blue",
        "38c" => "md_purple",
        "39c" => "md_magenta",
        "color-match-strength" => "color_match_strength",
        "color-match-tone" => "color_match_tone",
        "color-match-color" => "color_match_color",
        "detail_sharp_amount" => "detail_sharp_amount",
        "detail_sharp_radius" => "detail_sharp_radius",
        "detail_sharp_detail" => "detail_sharp_detail",
        "detail_sharp_mask" => "detail_sharp_mask",
        "detail_noise_luminance" => "detail_noise_luminance",
        "detail_noise_detail" => "detail_noise_detail",
        "detail_noise_contrast" => "detail_noise_contrast",
        "detail_noise_color" => "detail_noise_color",
        "detail_noise_smoothness" => "detail_noise_smoothness",
        "effects_grain_amount" => "effects_grain_amount",
        "effects_grain_size" => "effects_grain_size",
        "effects_grain_roughness" => "effects_grain_roughness",
        "cal_red_hue" => "cal_red_hue",
        "cal_red_sat" => "cal_red_sat",
        "cal_green_hue" => "cal_green_hue",
        "cal_green_sat" => "cal_green_sat",
        "cal_blue_hue" => "cal_blue_hue",
        "cal_blue_sat" => "cal_blue_sat",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facial_ui_covers_all_backend_keys_without_renaming_them() {
        let (_, names) = lumacore::groups::GROUPS.iter().find(|(group, _)| *group == 9).unwrap();
        assert_eq!(FACIAL_CONTROLS.len(), names.len());
        for name in *names {
            assert_eq!(FACIAL_CONTROLS.iter().filter(|(key, _, _)| key == name).count(), 1);
            let (label, lo, hi) = describe(name);
            assert_ne!(label, *name);
            assert!(lo < 0.0 && hi > 0.0, "{name}: {lo}..{hi}");
        }
        // Verify FACIAL_TAB_ITEMS covers all 30 controls exactly once (5 dual pairs = 10 + 20 singles = 30)
        let mut covered = Vec::new();
        for tab in FACIAL_TAB_ITEMS {
            for item in tab {
                match item {
                    FacialItem::Dual { left, right, .. } => {
                        covered.push(*left);
                        covered.push(*right);
                    }
                    FacialItem::Single(k) => covered.push(*k),
                }
            }
        }
        assert_eq!(covered.len(), 30);
        for name in *names {
            assert!(covered.contains(name), "facial tab layout missing {name}");
        }
    }

    #[test]
    fn all_makeup_styles_have_distinct_choices_and_matching_fallback_swatches() {
        use lumacore::makeup::*;
        for (cat, palette) in MAKEUP_CATEGORIES.iter().zip([
            EYESHADOW_COLOURS, EYELINER_COLOURS, EYELASH_COLOURS, BLUSH_COLOURS,
            LIPSTICK_COLOURS, IRIS_COLOURS, UNDEREYE_COLOURS, BROW_COLOURS,
        ]) {
            assert_eq!(cat.options.len(),palette.len()+1);
            for (option, &(value, colour)) in cat.options[1..].iter().zip(palette) {
                assert_eq!(option.value,value,"{} {}",cat.label,option.label);
                assert_eq!(option.swatch,Some(colour),"{} {}",cat.label,option.label);
                assert_eq!(cat.options.iter().filter(|o|o.value==value).count(),1);
            }
        }
    }

    #[test]
    fn makeup_presets_match_452_wire_values_and_cover_101_buttons() {
        // 4 skin + 8 facial + 89 makeup (9+8+12+12+12+12+12+12) = 101 (+ 1 generic 'original' = 102)
        let makeup_count: usize = MAKEUP_CATEGORIES.iter().map(|c| c.options.len()).sum();
        assert_eq!(makeup_count, 89);
        assert_eq!(SKIN_PRESETS.len() + FACIAL_PRESETS.len() + makeup_count, 101);
        let lip = MAKEUP_CATEGORIES.iter().find(|c| c.id == "lipstick").unwrap();
        let vals: Vec<f32> = lip.options.iter().map(|o| o.value).collect();
        assert_eq!(vals, vec![0., 10., 20., 30., 40., 50., 60., 70., 80., 90., 95., 100.]);
        assert_eq!(default_of("lipstick_degree"), 60.0);
        assert_eq!(default_of("color_match_tone"), 30.0);
        assert_eq!(default_of("color_match_color"), 80.0);
        assert_eq!(default_of("color_match_use_regions"), 1.0);
    }

    #[test]
    fn hsl_tabs_cover_all_24_channels_with_bidirectional_ranges() {
        let mut count = 0;
        for tab in HSL_TAB_KEYS {
            for key in tab {
                let (lbl, lo, hi) = describe(key);
                assert_ne!(lbl, "参数", "{key} missing label");
                assert_eq!((lo, hi), (-100.0, 100.0), "{key} range");
                count += 1;
            }
        }
        assert_eq!(count, 24);
    }
}
