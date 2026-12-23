//! Parameter groups of the original app, generated from docs/spec/pipeline-params.json
//! (paramGroups). The group number is also the processing order: a request recomputes from the
//! smallest group whose parameters changed.

/// (group number, parameter names) in processing order. Groups 10 to 12 hold no parameters.
pub const GROUPS: &[(u8, &[&str])] = &[
    (1, &["Remove_freckles_and_acne", "Remove_freckles", "Remove_acne", "Remove_moles", "reduce_dark_circles", "reduce_forehead_wrinkles", "reduce_glabellar_wrinkles", "reduce_periorbital_wrinkles", "reduce_nasolabial_folds", "reduce_cheek_wrinkles", "reduce_marionette_lines", "cloth_blemish_remove", "cloth_smooth", "cloth_detail", "cloth_wrinkle_remove", "cloth_large_fold", "cloth_edge_smooth", "cloth_prop_protect", "stray_hairs"]),
    (2, &["neutral_gray_skin_value", "mid_gray_volume", "texture_smooth_value", "High_low_sliderA_value", "High_frequency_abrasion", "Low_frequency_abrasion", "High_low_sliderA_body_value", "High_frequency_abrasion_body", "Low_frequency_abrasion_body", "guided_filter_v", "guided_filter_body_v", "moisturizing_grinding", "skin_details_v", "gloss_skin_value", "brightening_skin_tone_value", "whilening_skin_value", "rosy_skin_value", "skin_unify_face", "skin_unify_body", "skin_unify_body_light", "skin_unify_body_color_a", "skin_unify_body_color_b", "sewen_value_skin", "sediao_value_skin"]),
    (3, &["color_match_strength", "color_match_tone", "color_match_color", "color_match_use_regions"]),
    (4, &["idphoto_bg_color", "idphoto_edge", "idphoto_opacity", "bg_blemish_strength", "bg_depth_blur",
        "bg_focus_mode","bg_focus_x","bg_focus_y","bg_focus_width","bg_focus_feather","bg_focus_angle","bg_bokeh_shape","bg_bokeh_gain"]),
    (5, &["whitening_eyes", "whitening_eyes_value", "remove_red_eyes", "portrait_shadow", "portrait_shine", "portrait_jaw", "portrait_teeth", "portrait_eye_detail"]),
    (6, &["eyebrow_choice", "eyebrow_value", "eyebrow_degree", "eyemakeup_choice", "eyemakeup_value", "eyemakeup_degree", "eyeliner_choice", "eyeliner_value", "eyeliner_degree", "eyelash_choice", "eyelash_value", "eyelash_degree", "pupil_choice", "pupil_value", "pupil_degree", "undereye_choice", "undereye_value", "undereye_degree", "blush_choice", "blush_value", "blush_degree", "lipstick_choice", "lipstick_value", "lipstick_degree"]),
    (7, &["hair_color_choice", "hair_color_value", "hair_color_degree"]),
    (8, &["leg_thin", "waist_shin", "arm_thin"]),
    (9, &["thin_face_left", "thin_face_right", "left_temple_size", "right_temple_size", "left_cheekbone_strength_value", "right_cheekbone_strength_value", "face_width_v", "left_chin_strength_value", "right_chin_strength_value", "head_size", "among_people_size", "atrium_size", "chin_height_value", "left_eye_big_value", "right_eye_big_value", "eye_tilt_v", "eye_height_v", "eye_distan_v", "eye_up_down_v", "eye_width_v", "nose_celebration", "nose_up_down", "nose_left_right", "als_nasi_width_v", "nose_pointed", "mouth_size_v", "mouth_width", "mouth_up_down_v", "mouth_left_right_v", "mouth_tilt_v"]),
    (13, &["lique_version"]),
    (14, &["cube_preset_choice", "cube_intensity", "user_cube_filename"]),
    (15, &["sewen_c", "sediao_c", "exposure_c", "brightness_c", "contrast_c", "highlight_c", "shadow_c", "white_c", "black_c", "natural_saturation_c", "saturation_c"]),
    (16, &["curve_rgb_lut", "curve_red_lut", "curve_green_lut", "curve_blue_lut", "curve_state"]),
    (17, &["sx_red", "sx_orange", "sx_yellow", "sx_green", "sx_light_green", "sx_blue", "sx_purple", "sx_magenta", "bhd_red", "bhd_orange", "bhd_yellow", "bhd_green", "bhd_light_green", "bhd_blue", "bhd_purple", "bhd_magenta", "md_red", "md_orange", "md_yellow", "md_green", "md_light_green", "md_blue", "md_purple", "md_magenta"]),
    (18, &["cg_blend", "cg_balance", "cg_shadows_h", "cg_shadows_s", "cg_shadows_l", "cg_midtones_h", "cg_midtones_s", "cg_midtones_l", "cg_highlights_h", "cg_highlights_s", "cg_highlights_l", "cg_global_h", "cg_global_s", "cg_global_l", "cg_state"]),
    (19, &["detail_texture", "detail_moire", "detail_sharp_amount", "detail_sharp_radius", "detail_sharp_detail", "detail_sharp_mask", "detail_noise_luminance", "detail_noise_detail", "detail_noise_contrast", "detail_noise_color", "detail_noise_smoothness"]),
    (20, &["light_strength", "light_angle", "light_elevation", "light_warmth", "light_softness", "light_glow", "light_glow_radius", "light_glow_threshold", "light_clarity", "light_dehaze", "light_defog", "light_vignette",
        "light_recover", "face_light_strength", "face_light_angle", "face_light_warmth", "face_light_softness",
        "face_light_forehead", "face_light_orbit", "face_light_nose", "face_light_cheek", "face_light_chin", "face_light_eye",
        "subject_light_strength", "subject_light_warmth", "background_light_strength", "background_light_warmth", "subject_background_feather", "light_balance",
        "light_match_strength", "light_match_warmth", "light_match_direction", "light_match_regions",
        "effects_grain_amount", "effects_grain_size", "effects_grain_roughness"]),
    (21, &["cal_red_hue", "cal_red_sat", "cal_green_hue", "cal_green_sat", "cal_blue_hue", "cal_blue_sat"]),
];

/// (group number, what the group contains) for messages.
pub const NAMES: &[(u8, &str)] = &[
    (1, "祛斑祛痘、祛痣、黑眼圈、各类皱纹、衣服瑕疵、碎发"),
    (2, "皮肤调整"),
    (3, "AI 仿色"),
    (4, "证件照换背景、背景瑕疵"),
    (5, "面部精修"),
    (6, "妆容（含发色）"),
    (7, "染发"),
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
    (LOCAL_ADJUSTMENTS, "局部调色"),
];

/// First and last group of the pipeline as this engine runs it today.
pub const FIRST_COLOUR_GROUP: u8 = 14;
// The local layer stack is structured data, separate from the original flat slider table.
pub const LOCAL_ADJUSTMENTS: u8 = 22;
pub const LAST_GROUP: u8 = LOCAL_ADJUSTMENTS;

/// The groups the original handles in its browser with tables and formulas, ported here value
/// for value.
pub const COLOUR_GROUPS: &[u8] = &[14, 15, 16, 17, 18, 19, 20, 21];

/// The groups this engine processes, in order: 1 and 2 with classical approximations
/// (see blemish.rs and skin.rs), 9 五官重塑 around four anchors (reshape.rs), 13 the brush of
/// 液化 (liquify.rs), 14 to 21 ported value for value.
pub const PROCESSED: &[u8] = &[1, 2, 3, 4, 5, 6, 7, 8, 9, 13, 14, 15, 16, 17, 18, 19, 20, 21, LOCAL_ADJUSTMENTS];

/// Parameters of the approximated groups that the engine acts on. They are approximations, so
/// they are not reported as missing.
pub const APPROXIMATED: &[&str] = &[
    "Remove_freckles_and_acne", "Remove_freckles", "Remove_acne", "Remove_moles",
    "reduce_forehead_wrinkles", "reduce_glabellar_wrinkles", "reduce_periorbital_wrinkles",
    "reduce_nasolabial_folds", "reduce_cheek_wrinkles", "reduce_marionette_lines",
    "neutral_gray_skin_value", "mid_gray_volume", "texture_smooth_value", "High_low_sliderA_value",
    "High_frequency_abrasion", "Low_frequency_abrasion", "High_low_sliderA_body_value",
    "High_frequency_abrasion_body", "Low_frequency_abrasion_body", "guided_filter_v",
    "guided_filter_body_v", "moisturizing_grinding", "gloss_skin_value", "skin_details_v",
    "brightening_skin_tone_value", "whilening_skin_value", "rosy_skin_value", "skin_unify_face",
    "skin_unify_body", "skin_unify_body_light", "skin_unify_body_color_a", "skin_unify_body_color_b",
    "sewen_value_skin", "sediao_value_skin",
];

/// 属于已处理分组、但只有一部分滑杆真的生效的参数。
/// 第 6 组的 7 项妆容（眼影/眼线/睫毛/瞳孔/卧蚕/腮红/眉毛）已全部接入，
/// 目前没有需要单独报告的参数。
pub const PARTIAL: &[&str] = &[];

/// Parameters that carry no look of their own (version switches, file names), so they are never
/// reported as missing.
pub const INERT: &[&str] = &["lique_version", "user_cube_filename", "cube_preset_choice"];

/// The group a parameter belongs to, if it is known.
pub fn group_of(param: &str) -> Option<u8> {
    if param == "light_profile" { return Some(20); }
    if param == "local_layers" {
        return Some(LOCAL_ADJUSTMENTS);
    }
    GROUPS.iter().find(|(_, names)| names.contains(&param)).map(|(g, _)| *g)
}

/// Human readable name of a group.
pub fn name_of(group: u8) -> &'static str {
    NAMES.iter().find(|(g, _)| *g == group).map(|(_, n)| *n).unwrap_or("未知分组")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_are_in_order_and_the_colour_groups_are_known() {
        let nums: Vec<u8> = GROUPS.iter().map(|(g, _)| *g).collect();
        assert!(nums.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(group_of("exposure_c"), Some(15));
        assert_eq!(group_of("curve_state"), Some(16));
        assert_eq!(group_of("sx_red"), Some(17));
        assert_eq!(group_of("cg_blend"), Some(18));
        assert_eq!(group_of("detail_sharp_amount"), Some(19));
        assert_eq!(group_of("effects_grain_amount"), Some(20));
        assert_eq!(group_of("cal_blue_sat"), Some(21));
        assert_eq!(group_of("Remove_acne"), Some(1));
        assert_eq!(group_of("whilening_skin_value"), Some(2));
        assert_eq!(group_of("not_a_param"), None);
        assert_eq!(name_of(19), "细节");
        assert!(COLOUR_GROUPS.iter().all(|g| (FIRST_COLOUR_GROUP..=LAST_GROUP).contains(g)));
        for name in APPROXIMATED {
            let group = group_of(name).unwrap_or_else(|| panic!("{name} is not a parameter"));
            assert!(PROCESSED.contains(&group) && !COLOUR_GROUPS.contains(&group), "{name} belongs to group {group}");
        }
    }
}
