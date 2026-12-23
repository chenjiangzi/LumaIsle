//! Canonical LumaIsle controls for the editor, JSON import and model tools.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamSpec {
    pub name: &'static str,
    pub label: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
}

impl ParamSpec {
    pub fn range(&self) -> (f32, f32) {
        (self.min, self.max)
    }
}

/// Shared slider definitions.
pub const PARAMS: &[ParamSpec] = &[
    ParamSpec { name: "High_frequency_abrasion", label: "高频强度", min: -100.0f32, max: 100.0f32, default: 5.0f32 },
    ParamSpec { name: "High_frequency_abrasion_body", label: "高频强度", min: -100.0f32, max: 100.0f32, default: 5.0f32 },
    ParamSpec { name: "High_low_sliderA_body_value", label: "高低频磨皮（身体）", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "High_low_sliderA_value", label: "高低频磨皮（脸部）", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "Low_frequency_abrasion", label: "低频强度", min: 0.0f32, max: 100.0f32, default: 65.0f32 },
    ParamSpec { name: "Low_frequency_abrasion_body", label: "低频强度", min: 0.0f32, max: 100.0f32, default: 65.0f32 },
    ParamSpec { name: "Remove_acne", label: "祛痘", min: 0.0f32, max: 100.0f32, default: 100.0f32 },
    ParamSpec { name: "Remove_freckles", label: "祛斑", min: 0.0f32, max: 100.0f32, default: 100.0f32 },
    ParamSpec { name: "Remove_freckles_and_acne", label: "祛斑祛痘", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "Remove_moles", label: "质感", min: 0.0f32, max: 100.0f32, default: 100.0f32 },
    ParamSpec { name: "arm_thin", label: "瘦手臂", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "bg_blemish_strength", label: "纯色背景强度new", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "bg_depth_blur", label: "背景虚化", min: 0., max: 100., default: 0. },
    ParamSpec { name: "bg_focus_mode", label: "对焦模式", min: 0., max: 3., default: 0. },
    ParamSpec { name: "bg_focus_x", label: "焦点水平位置", min: 0., max: 100., default: 50. },
    ParamSpec { name: "bg_focus_y", label: "焦点垂直位置", min: 0., max: 100., default: 50. },
    ParamSpec { name: "bg_focus_width", label: "清晰范围", min: 0., max: 100., default: 25. },
    ParamSpec { name: "bg_focus_feather", label: "景深过渡", min: 1., max: 100., default: 38. },
    ParamSpec { name: "bg_focus_angle", label: "焦平面角度", min: -90., max: 90., default: 0. },
    ParamSpec { name: "bg_bokeh_shape", label: "光斑形状", min: 0., max: 4., default: 0. },
    ParamSpec { name: "bg_bokeh_gain", label: "光斑亮度", min: 0., max: 100., default: 0. },
    ParamSpec { name: "portrait_shadow", label: "面部阴影淡化", min: 0., max: 100., default: 0. },
    ParamSpec { name: "portrait_shine", label: "油光抑制", min: 0., max: 100., default: 0. },
    ParamSpec { name: "portrait_jaw", label: "下颌收紧", min: 0., max: 100., default: 0. },
    ParamSpec { name: "portrait_teeth", label: "牙齿美白", min: 0., max: 100., default: 0. },
    ParamSpec { name: "portrait_eye_detail", label: "眼部清晰度", min: 0., max: 100., default: 0. },
    ParamSpec { name: "black_c", label: "黑色", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "brightening_skin_tone_value", label: "肤色透亮", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "brightness_c", label: "亮度", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "cal_blue_hue", label: "色相", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "cal_blue_sat", label: "饱和度", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "cal_green_hue", label: "色相", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "cal_green_sat", label: "饱和度", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "cal_red_hue", label: "色相", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "cal_red_sat", label: "饱和度", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "cloth_blemish_remove", label: "衣服祛瑕疵 ?", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "cloth_detail", label: "衣服细节", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "cloth_smooth", label: "衣服平滑", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "cloth_wrinkle_remove", label: "衣服光影均匀", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "cloth_large_fold", label: "大褶皱减弱", min: 0., max: 100., default: 0. },
    ParamSpec { name: "cloth_edge_smooth", label: "衣服边缘平整", min: 0., max: 100., default: 0. },
    ParamSpec { name: "cloth_prop_protect", label: "道具保护", min: 0., max: 100., default: 0. },
    ParamSpec { name: "contrast_c", label: "对比度", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "cube_intensity", label: "滤镜强度", min: 0.0f32, max: 100.0f32, default: 100.0f32 },
    ParamSpec { name: "detail_noise_color", label: "颜色", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "detail_noise_contrast", label: "明亮度对比度", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "detail_noise_detail", label: "明亮度细节", min: 0.0f32, max: 100.0f32, default: 50.0f32 },
    ParamSpec { name: "detail_noise_luminance", label: "明亮度", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "detail_noise_smoothness", label: "颜色平滑度", min: 0.0f32, max: 100.0f32, default: 50.0f32 },
    ParamSpec { name: "detail_texture", label: "纹理", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "detail_moire", label: "彩色摩尔纹抑制", min: 0.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "detail_sharp_amount", label: "数量", min: 0.0f32, max: 150.0f32, default: 0.0f32 },
    ParamSpec { name: "detail_sharp_detail", label: "细节", min: 0.0f32, max: 100.0f32, default: 25.0f32 },
    ParamSpec { name: "detail_sharp_mask", label: "蒙版?", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "detail_sharp_radius", label: "半径", min: 5.0f32, max: 30.0f32, default: 10.0f32 },
    ParamSpec { name: "light_strength", label: "重塑强度", min: 0., max: 100., default: 0. },
    ParamSpec { name: "light_angle", label: "光源方向", min: -180., max: 180., default: 120. },
    ParamSpec { name: "light_elevation", label: "光源高度", min: 0., max: 90., default: 45. },
    ParamSpec { name: "light_warmth", label: "灯光冷暖", min: -100., max: 100., default: 0. },
    ParamSpec { name: "light_softness", label: "光线柔和度", min: 1., max: 100., default: 36. },
    ParamSpec { name: "light_glow", label: "发光强度", min: 0., max: 100., default: 0. },
    ParamSpec { name: "light_glow_radius", label: "扩散半径", min: 1., max: 100., default: 40. },
    ParamSpec { name: "light_glow_threshold", label: "高光阈值", min: 0., max: 98., default: 62. },
    ParamSpec { name: "light_clarity", label: "清晰度", min: -100., max: 100., default: 0. },
    ParamSpec { name: "light_defog", label: "智能祛雾", min: 0., max: 100., default: 0. },
    ParamSpec { name: "light_dehaze", label: "去雾", min: -100., max: 100., default: 0. },
    ParamSpec { name: "light_vignette", label: "暗角", min: -100., max: 100., default: 0. },
    ParamSpec { name: "light_recover", label: "原光层次", min: 0., max: 100., default: 0. },
    ParamSpec { name: "face_light_strength", label: "五官补光强度", min: 0., max: 100., default: 0. },
    ParamSpec { name: "face_light_angle", label: "照入方向", min: -180., max: 180., default: 135. },
    ParamSpec { name: "face_light_warmth", label: "补光冷暖", min: -100., max: 100., default: 0. },
    ParamSpec { name: "face_light_softness", label: "补光柔和度", min: 1., max: 100., default: 55. },
    ParamSpec { name: "face_light_forehead", label: "额头", min: 0., max: 100., default: 65. },
    ParamSpec { name: "face_light_orbit", label: "眼周", min: 0., max: 100., default: 85. },
    ParamSpec { name: "face_light_nose", label: "鼻梁", min: 0., max: 100., default: 50. },
    ParamSpec { name: "face_light_cheek", label: "面颊", min: 0., max: 100., default: 100. },
    ParamSpec { name: "face_light_chin", label: "下巴", min: 0., max: 100., default: 60. },
    ParamSpec { name: "face_light_eye", label: "眼神光", min: 0., max: 100., default: 0. },
    ParamSpec { name: "subject_light_strength", label: "人物明暗", min: -100., max: 100., default: 0. },
    ParamSpec { name: "subject_light_warmth", label: "人物冷暖", min: -100., max: 100., default: 0. },
    ParamSpec { name: "background_light_strength", label: "背景明暗", min: -100., max: 100., default: 0. },
    ParamSpec { name: "background_light_warmth", label: "背景冷暖", min: -100., max: 100., default: 0. },
    ParamSpec { name: "subject_background_feather", label: "边缘过渡", min: 0., max: 100., default: 35. },
    ParamSpec { name: "light_balance", label: "逆光平衡", min: 0., max: 100., default: 0. },
    ParamSpec { name: "light_match_strength", label: "光线匹配强度", min: 0., max: 100., default: 0. },
    ParamSpec { name: "light_match_warmth", label: "跟随冷暖", min: 0., max: 100., default: 0. },
    ParamSpec { name: "light_match_direction", label: "跟随光向", min: 0., max: 100., default: 45. },
    ParamSpec { name: "light_match_regions", label: "分区匹配", min: 0., max: 100., default: 0. },
    ParamSpec { name: "effects_grain_amount", label: "数量", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "effects_grain_roughness", label: "粗糙度", min: 0.0f32, max: 100.0f32, default: 50.0f32 },
    ParamSpec { name: "effects_grain_size", label: "大小", min: 0.0f32, max: 100.0f32, default: 25.0f32 },
    ParamSpec { name: "exposure_c", label: "曝光", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "gloss_skin_value", label: "光泽度", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "guided_filter_body_v", label: "水润磨皮（身体）", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "guided_filter_v", label: "水润磨皮（脸部）", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "hair_color_choice", label: "发色选择✅", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "hair_color_degree", label: "发色程度✅", min: 0.0f32, max: 60.0f32, default: 60.0f32 },
    ParamSpec { name: "highlight_c", label: "高光", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "idphoto_edge", label: "边缘调整", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "idphoto_opacity", label: "不透明度", min: 0.0f32, max: 100.0f32, default: 100.0f32 },
    ParamSpec { name: "leg_thin", label: "瘦腿", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "mid_gray_volume", label: "中性灰立体new", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "moisturizing_grinding", label: "表面磨皮（脸部）", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "natural_saturation_c", label: "自然饱和度", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "neutral_gray_skin_value", label: "中性灰平整new", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "reduce_cheek_wrinkles", label: "祛脸颊纹", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "reduce_dark_circles", label: "祛黑眼圈", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "reduce_forehead_wrinkles", label: "祛抬头纹", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "reduce_glabellar_wrinkles", label: "祛川字纹", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "reduce_marionette_lines", label: "祛木偶纹", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "reduce_nasolabial_folds", label: "祛法令纹", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "reduce_periorbital_wrinkles", label: "祛眼周纹beta", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "rosy_skin_value", label: "皮肤红润", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "saturation_c", label: "饱和度", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "sediao_c", label: "色调", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "sediao_value_skin", label: "肤色色调", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "sewen_c", label: "色温", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "sewen_value_skin", label: "肤色色温", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "shadow_c", label: "阴影", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "skin_details_v", label: "皮肤细节", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "skin_unify_body", label: "肤色统一（身体）?", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "skin_unify_body_color_a", label: "颜色", min: 0.0f32, max: 100.0f32, default: 100.0f32 },
    ParamSpec { name: "skin_unify_body_color_b", label: "匹配脸部", min: 0.0f32, max: 100.0f32, default: 70.0f32 },
    ParamSpec { name: "skin_unify_body_light", label: "影调", min: 0.0f32, max: 100.0f32, default: 25.0f32 },
    ParamSpec { name: "skin_unify_face", label: "肤色统一（脸部）", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "stray_hairs", label: "祛碎发new", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "texture_smooth_value", label: "质感磨皮new", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "waist_shin", label: "瘦腰", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "whilening_skin_value", label: "肤色美白", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "white_c", label: "白色", min: -100.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "whitening_eyes", label: "亮眼", min: 0.0f32, max: 100.0f32, default: 0.0f32 },
    ParamSpec { name: "color_match_strength", label: "整体效果", min: 0.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "color_match_tone", label: "影调", min: 0.0, max: 100.0, default: 30.0 },
    ParamSpec { name: "color_match_color", label: "色彩", min: 0.0, max: 100.0, default: 80.0 },
    ParamSpec { name: "color_match_use_regions", label: "分区保护", min: 0.0, max: 1.0, default: 1.0 },
    ParamSpec { name: "idphoto_bg_color", label: "背景底色", min: 0.0, max: 30.0, default: 0.0 },
    ParamSpec { name: "remove_red_eyes", label: "祛红眼", min: 0.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "eyebrow_choice", label: "眉毛样式", min: 0.0, max: 110.0, default: 0.0 },
    ParamSpec { name: "eyebrow_degree", label: "眉毛程度", min: 0.0, max: 100.0, default: 60.0 },
    ParamSpec { name: "eyemakeup_choice", label: "眼妆样式", min: 0.0, max: 80.0, default: 0.0 },
    ParamSpec { name: "eyemakeup_degree", label: "眼妆程度", min: 0.0, max: 100.0, default: 60.0 },
    ParamSpec { name: "eyeliner_choice", label: "眼线样式", min: 0.0, max: 70.0, default: 0.0 },
    ParamSpec { name: "eyeliner_degree", label: "眼线程度", min: 0.0, max: 100.0, default: 60.0 },
    ParamSpec { name: "eyelash_choice", label: "睫毛样式", min: 0.0, max: 110.0, default: 0.0 },
    ParamSpec { name: "eyelash_degree", label: "睫毛程度", min: 0.0, max: 100.0, default: 60.0 },
    ParamSpec { name: "pupil_choice", label: "美瞳样式", min: 0.0, max: 110.0, default: 0.0 },
    ParamSpec { name: "pupil_degree", label: "美瞳程度", min: 0.0, max: 100.0, default: 60.0 },
    ParamSpec { name: "undereye_choice", label: "卧蚕样式", min: 0.0, max: 110.0, default: 0.0 },
    ParamSpec { name: "undereye_degree", label: "卧蚕程度", min: 0.0, max: 100.0, default: 60.0 },
    ParamSpec { name: "blush_choice", label: "腮红样式", min: 0.0, max: 110.0, default: 0.0 },
    ParamSpec { name: "blush_degree", label: "腮红程度", min: 0.0, max: 100.0, default: 60.0 },
    ParamSpec { name: "lipstick_choice", label: "口红样式", min: 0.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "lipstick_degree", label: "口红程度", min: 0.0, max: 100.0, default: 60.0 },
    ParamSpec { name: "sx_red", label: "红色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "sx_orange", label: "橙色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "sx_yellow", label: "黄色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "sx_green", label: "绿色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "sx_light_green", label: "浅绿色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "sx_blue", label: "蓝色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "sx_purple", label: "紫色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "sx_magenta", label: "洋红", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "bhd_red", label: "红色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "bhd_orange", label: "橙色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "bhd_yellow", label: "黄色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "bhd_green", label: "绿色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "bhd_light_green", label: "浅绿色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "bhd_blue", label: "蓝色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "bhd_purple", label: "紫色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "bhd_magenta", label: "洋红", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "md_red", label: "红色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "md_orange", label: "橙色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "md_yellow", label: "黄色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "md_green", label: "绿色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "md_light_green", label: "浅绿色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "md_blue", label: "蓝色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "md_purple", label: "紫色", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "md_magenta", label: "洋红", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "cg_blend", label: "混合", min: 0.0, max: 100.0, default: 50.0 },
    ParamSpec { name: "cg_balance", label: "平衡", min: -100.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "cg_shadows_h", label: "阴影色相", min: 0.0, max: 360.0, default: 0.0 },
    ParamSpec { name: "cg_shadows_s", label: "阴影饱和度", min: 0.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "cg_shadows_l", label: "阴影明度", min: 0.0, max: 100.0, default: 50.0 },
    ParamSpec { name: "cg_midtones_h", label: "中间调色相", min: 0.0, max: 360.0, default: 0.0 },
    ParamSpec { name: "cg_midtones_s", label: "中间调饱和度", min: 0.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "cg_midtones_l", label: "中间调明度", min: 0.0, max: 100.0, default: 50.0 },
    ParamSpec { name: "cg_highlights_h", label: "高光色相", min: 0.0, max: 360.0, default: 0.0 },
    ParamSpec { name: "cg_highlights_s", label: "高光饱和度", min: 0.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "cg_highlights_l", label: "高光明度", min: 0.0, max: 100.0, default: 50.0 },
    ParamSpec { name: "cg_global_h", label: "全局色相", min: 0.0, max: 360.0, default: 0.0 },
    ParamSpec { name: "cg_global_s", label: "全局饱和度", min: 0.0, max: 100.0, default: 0.0 },
    ParamSpec { name: "cg_global_l", label: "全局明度", min: 0.0, max: 100.0, default: 50.0 },
    ParamSpec { name: "thin_face_left", label: "瘦脸（左）", min: -100., max: 100., default: 0. },
    ParamSpec { name: "thin_face_right", label: "瘦脸（右）", min: -100., max: 100., default: 0. },
    ParamSpec { name: "left_temple_size", label: "太阳穴（左）", min: -100., max: 100., default: 0. },
    ParamSpec { name: "right_temple_size", label: "太阳穴（右）", min: -100., max: 100., default: 0. },
    ParamSpec { name: "left_cheekbone_strength_value", label: "颧骨（左）", min: -100., max: 100., default: 0. },
    ParamSpec { name: "right_cheekbone_strength_value", label: "颧骨（右）", min: -100., max: 100., default: 0. },
    ParamSpec { name: "face_width_v", label: "脸宽", min: -100., max: 100., default: 0. },
    ParamSpec { name: "head_size", label: "头大小", min: -100., max: 100., default: 0. },
    ParamSpec { name: "left_chin_strength_value", label: "尖下巴（左）", min: -100., max: 100., default: 0. },
    ParamSpec { name: "right_chin_strength_value", label: "尖下巴（右）", min: -100., max: 100., default: 0. },
    ParamSpec { name: "among_people_size", label: "人中", min: -100., max: 100., default: 0. },
    ParamSpec { name: "atrium_size", label: "中庭", min: -100., max: 100., default: 0. },
    ParamSpec { name: "chin_height_value", label: "下巴高度", min: -100., max: 100., default: 0. },
    ParamSpec { name: "left_eye_big_value", label: "大小（左）", min: -100., max: 100., default: 0. },
    ParamSpec { name: "right_eye_big_value", label: "大小（右）", min: -100., max: 100., default: 0. },
    ParamSpec { name: "eye_height_v", label: "高度", min: -100., max: 100., default: 0. },
    ParamSpec { name: "eye_width_v", label: "宽度", min: -100., max: 100., default: 0. },
    ParamSpec { name: "eye_up_down_v", label: "上下", min: -100., max: 100., default: 0. },
    ParamSpec { name: "eye_distan_v", label: "间距", min: -100., max: 100., default: 0. },
    ParamSpec { name: "eye_tilt_v", label: "倾斜", min: -100., max: 100., default: 0. },
    ParamSpec { name: "nose_celebration", label: "宽度", min: -100., max: 100., default: 0. },
    ParamSpec { name: "nose_up_down", label: "上下", min: -100., max: 100., default: 0. },
    ParamSpec { name: "nose_left_right", label: "左右", min: -100., max: 100., default: 0. },
    ParamSpec { name: "als_nasi_width_v", label: "鼻翼", min: -100., max: 100., default: 0. },
    ParamSpec { name: "nose_pointed", label: "鼻尖", min: -100., max: 100., default: 0. },
    ParamSpec { name: "mouth_size_v", label: "大小", min: -100., max: 100., default: 0. },
    ParamSpec { name: "mouth_width", label: "宽度", min: -100., max: 100., default: 0. },
    ParamSpec { name: "mouth_up_down_v", label: "上下", min: -100., max: 100., default: 0. },
    ParamSpec { name: "mouth_left_right_v", label: "左右", min: -100., max: 100., default: 0. },
    ParamSpec { name: "mouth_tilt_v", label: "倾斜", min: -100., max: 100., default: 0. },
];

/// Look one up by name (exact).
pub fn get(name: &str) -> Option<&'static ParamSpec> {
    PARAMS.iter().find(|p| p.name == name)
}

/// Range of a parameter, when the table knows it.
pub fn range(name: &str) -> Option<(f32, f32)> {
    get(name).map(|p| p.range())
}

/// Chinese label of a parameter, when the table knows it.
pub fn label(name: &str) -> Option<&'static str> {
    get(name).map(|p| p.label)
}

/// Default value of a parameter, when the table knows it.
pub fn default_of(name: &str) -> Option<f32> {
    get(name).map(|p| p.default)
}

/// Problems worth reporting: entries that are not parameters, duplicate names, empty ranges.
pub fn audit() -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for spec in PARAMS {
        if crate::groups::group_of(spec.name).is_none() {
            problems.push(format!("{} 不在 21 组参数里", spec.name));
        }
        if seen.contains(&spec.name) {
            problems.push(format!("{} 重复", spec.name));
        }
        seen.push(spec.name);
        if spec.min >= spec.max {
            problems.push(format!("{} 的范围 {}..{} 不合法", spec.name, spec.min, spec.max));
        }
        if !(spec.min..=spec.max).contains(&spec.default) {
            problems.push(format!("{} 的默认值 {} 超出范围 {}..{}", spec.name, spec.default, spec.min, spec.max));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_is_a_real_parameter_and_the_table_is_clean() {
        assert!(audit().is_empty(), "{:?}", audit());
        assert!(PARAMS.len() >= 80, "只收录了 {} 项", PARAMS.len());
    }

    #[test]
    fn known_ranges_match_the_original_app() {
        assert_eq!(range("gloss_skin_value"), Some((-100.0, 100.0)));
        assert_eq!(range("High_frequency_abrasion"), Some((-100.0, 100.0)));
        assert_eq!(range("waist_shin"), Some((-100.0, 100.0)));
        assert_eq!(range("hair_color_degree"), Some((0.0, 60.0)));
        assert_eq!(range("detail_sharp_amount"), Some((0.0, 150.0)));
        assert_eq!(range("exposure_c"), Some((-100.0, 100.0)));
        assert_eq!(range("whilening_skin_value"), Some((0.0, 100.0)));
        assert_eq!(range("no_such_param"), None);
    }
}

pub const FACIAL_CONTROLS: &[(&str, &str, usize)] = &[
    ("thin_face_left", "瘦脸（左）", 0),
    ("thin_face_right", "瘦脸（右）", 0),
    ("left_temple_size", "太阳穴（左）", 0),
    ("right_temple_size", "太阳穴（右）", 0),
    ("left_cheekbone_strength_value", "颧骨（左）", 0),
    ("right_cheekbone_strength_value", "颧骨（右）", 0),
    ("face_width_v", "脸宽", 0),
    ("head_size", "头大小", 0),
    ("left_chin_strength_value", "尖下巴（左）", 0),
    ("right_chin_strength_value", "尖下巴（右）", 0),
    ("among_people_size", "人中", 0),
    ("atrium_size", "中庭", 0),
    ("chin_height_value", "下巴高度", 0),
    ("left_eye_big_value", "大小（左）", 1),
    ("right_eye_big_value", "大小（右）", 1),
    ("eye_height_v", "高度", 1),
    ("eye_width_v", "宽度", 1),
    ("eye_up_down_v", "上下", 1),
    ("eye_distan_v", "间距", 1),
    ("eye_tilt_v", "倾斜", 1),
    ("nose_celebration", "宽度", 2),
    ("nose_up_down", "上下", 2),
    ("nose_left_right", "左右", 2),
    ("als_nasi_width_v", "鼻翼", 2),
    ("nose_pointed", "鼻尖", 2),
    ("mouth_size_v", "大小", 3),
    ("mouth_width", "宽度", 3),
    ("mouth_up_down_v", "上下", 3),
    ("mouth_left_right_v", "左右", 3),
    ("mouth_tilt_v", "倾斜", 3),
];

#[derive(Clone, Copy, Debug)]
pub struct MakeupOption {
    pub label: &'static str,
    pub value: f32,
    pub swatch: Option<[u8; 3]>,
}

#[derive(Clone, Copy, Debug)]
pub struct MakeupCategory {
    #[allow(dead_code)]
    pub id: &'static str,
    pub label: &'static str,
    pub choice_key: &'static str,
    pub degree_key: &'static str,
    pub degree_label: &'static str,
    /// True for 美瞳 / 卧蚕 / 眉毛 which are hidden/unmounted in default legacy view.
    #[allow(dead_code)]
    pub hidden_in_452: bool,
    pub options: &'static [MakeupOption],
}

pub const MAKEUP_CATEGORIES: &[MakeupCategory] = &[
    MakeupCategory {
        id: "eyemakeup",
        label: "眼妆",
        choice_key: "eyemakeup_choice",
        degree_key: "eyemakeup_degree",
        degree_label: "眼妆程度",
        hidden_in_452: false,
        options: &[
            MakeupOption { label: "原图", value: 0.0, swatch: None },
            MakeupOption { label: "自然", value: 10.0, swatch: Some([0x9c, 0x7b, 0x6a]) },
            MakeupOption { label: "猫系", value: 20.0, swatch: Some([0x6d, 0x4a, 0x3f]) },
            MakeupOption { label: "碎砖", value: 30.0, swatch: Some([0x8a, 0x4b, 0x3a]) },
            MakeupOption { label: "大地", value: 40.0, swatch: Some([0x7a, 0x60, 0x48]) },
            MakeupOption { label: "烟粉", value: 50.0, swatch: Some([0x8f, 0x6a, 0x74]) },
            MakeupOption { label: "清透", value: 60.0, swatch: Some([0xb0, 0x96, 0x8a]) },
            MakeupOption { label: "烟熏紫", value: 70.0, swatch: Some([0x6a, 0x54, 0x6e]) },
            MakeupOption { label: "厚涂", value: 80.0, swatch: Some([0x5a, 0x44, 0x44]) },
        ],
    },
    MakeupCategory {
        id: "eyeliner",
        label: "眼线",
        choice_key: "eyeliner_choice",
        degree_key: "eyeliner_degree",
        degree_label: "眼线程度",
        hidden_in_452: false,
        options: &[
            MakeupOption { label: "原图", value: 0.0, swatch: None },
            MakeupOption { label: "自然", value: 10.0, swatch: Some([0x2a, 0x22, 0x20]) },
            MakeupOption { label: "内眼线", value: 20.0, swatch: Some([0x1e, 0x18, 0x16]) },
            MakeupOption { label: "平拉", value: 30.0, swatch: Some([0x24, 0x1c, 0x1a]) },
            MakeupOption { label: "长眼尾", value: 40.0, swatch: Some([0x18, 0x14, 0x12]) },
            MakeupOption { label: "全包", value: 50.0, swatch: Some([0x14, 0x10, 0x0e]) },
            MakeupOption { label: "小翘尾", value: 60.0, swatch: Some([0x1a, 0x16, 0x14]) },
            MakeupOption { label: "上扬", value: 70.0, swatch: Some([0x22, 0x1a, 0x18]) },
        ],
    },
    MakeupCategory {
        id: "eyelash",
        label: "睫毛",
        choice_key: "eyelash_choice",
        degree_key: "eyelash_degree",
        degree_label: "睫毛程度",
        hidden_in_452: false,
        options: &[
            MakeupOption { label: "原图", value: 0.0, swatch: None },
            MakeupOption { label: "原生", value: 10.0, swatch: Some([0x26, 0x1e, 0x1c]) },
            MakeupOption { label: "兔系", value: 20.0, swatch: Some([0x1a, 0x14, 0x12]) },
            MakeupOption { label: "太阳花", value: 30.0, swatch: Some([0x20, 0x18, 0x16]) },
            MakeupOption { label: "洋娃娃", value: 40.0, swatch: Some([0x16, 0x12, 0x10]) },
            MakeupOption { label: "小恶魔", value: 50.0, swatch: Some([0x12, 0x0e, 0x0c]) },
            MakeupOption { label: "美式甜心", value: 60.0, swatch: Some([0x1c, 0x16, 0x14]) },
            MakeupOption { label: "自然", value: 70.0, swatch: Some([0x20, 0x1a, 0x18]) },
            MakeupOption { label: "芭比", value: 80.0, swatch: Some([0x14, 0x10, 0x0e]) },
            MakeupOption { label: "漫画", value: 90.0, swatch: Some([0x18, 0x14, 0x12]) },
            MakeupOption { label: "下垂", value: 100.0, swatch: Some([0x1e, 0x18, 0x16]) },
            MakeupOption { label: "盐系", value: 110.0, swatch: Some([0x24, 0x1e, 0x1c]) },
        ],
    },
    MakeupCategory {
        id: "rouge",
        label: "腮红",
        choice_key: "blush_choice",
        degree_key: "blush_degree",
        degree_label: "腮红程度",
        hidden_in_452: false,
        options: &[
            MakeupOption { label: "原图", value: 0.0, swatch: None },
            MakeupOption { label: "自然", value: 10.0, swatch: Some([0xe8, 0x9f, 0xa8]) },
            MakeupOption { label: "动漫", value: 20.0, swatch: Some([0xe8, 0x8f, 0x7e]) },
            MakeupOption { label: "日系", value: 30.0, swatch: Some([0xf0, 0xab, 0x92]) },
            MakeupOption { label: "活力", value: 40.0, swatch: Some([0xe8, 0x9a, 0x6a]) },
            MakeupOption { label: "稳重", value: 50.0, swatch: Some([0xd8, 0x6a, 0x6a]) },
            MakeupOption { label: "贴眼", value: 60.0, swatch: Some([0xb9, 0x86, 0xb0]) },
            MakeupOption { label: "高原红", value: 70.0, swatch: Some([0xa8, 0x7d, 0x6a]) },
            MakeupOption { label: "秋日", value: 80.0, swatch: Some([0xe0, 0xa0, 0x96]) },
            MakeupOption { label: "氛围", value: 90.0, swatch: Some([0xf0, 0xb8, 0xa8]) },
            MakeupOption { label: "柔粉", value: 100.0, swatch: Some([0xd8, 0x9c, 0x94]) },
            MakeupOption { label: "幼稚", value: 110.0, swatch: Some([0xe4, 0xa6, 0x9e]) },
        ],
    },
    MakeupCategory {
        id: "lipstick",
        label: "口红",
        choice_key: "lipstick_choice",
        degree_key: "lipstick_degree",
        degree_label: "口红程度",
        hidden_in_452: false,
        options: &[
            MakeupOption { label: "原图", value: 0.0, swatch: None },
            MakeupOption { label: "柔粉", value: 10.0, swatch: Some([0xde, 0x98, 0x9d]) },
            MakeupOption { label: "暗红", value: 20.0, swatch: Some([0x73, 0x17, 0x11]) },
            MakeupOption { label: "草莓红", value: 30.0, swatch: Some([0xa6, 0x36, 0x36]) },
            MakeupOption { label: "南瓜", value: 40.0, swatch: Some([0xc3, 0x73, 0x3d]) },
            MakeupOption { label: "正红", value: 50.0, swatch: Some([0xc0, 0x2e, 0x3b]) },
            MakeupOption { label: "桑葚", value: 60.0, swatch: Some([0x85, 0x28, 0x28]) },
            MakeupOption { label: "粉紫", value: 70.0, swatch: Some([0xe0, 0x66, 0x80]) },
            MakeupOption { label: "活力橙", value: 80.0, swatch: Some([0xe6, 0x51, 0x21]) },
            MakeupOption { label: "西柚", value: 90.0, swatch: Some([0xf1, 0x81, 0x57]) },
            MakeupOption { label: "火龙果", value: 95.0, swatch: Some([0x97, 0x4e, 0x59]) },
            MakeupOption { label: "枫叶", value: 100.0, swatch: Some([0xd3, 0x8a, 0x79]) },
        ],
    },
    MakeupCategory {
        id: "pupil",
        label: "美瞳",
        choice_key: "pupil_choice",
        degree_key: "pupil_degree",
        degree_label: "美瞳程度",
        hidden_in_452: true,
        options: &[
            MakeupOption { label: "原图", value: 0.0, swatch: None },
            MakeupOption { label: "自然", value: 10.0, swatch: Some([0x5a, 0x42, 0x30]) },
            MakeupOption { label: "棕色", value: 20.0, swatch: Some([0x6b, 0x4a, 0x2e]) },
            MakeupOption { label: "灰色", value: 30.0, swatch: Some([0x7a, 0x7a, 0x7e]) },
            MakeupOption { label: "蓝色", value: 40.0, swatch: Some([0x3d, 0x5b, 0x86]) },
            MakeupOption { label: "绿色", value: 50.0, swatch: Some([0x3f, 0x6b, 0x4a]) },
            MakeupOption { label: "紫色", value: 60.0, swatch: Some([0x5d, 0x48, 0x78]) },
            MakeupOption { label: "琥珀色", value: 70.0, swatch: Some([0x6f, 0x5a, 0x3a]) },
            MakeupOption { label: "黑色", value: 80.0, swatch: Some([0x1a, 0x16, 0x14]) },
            MakeupOption { label: "红色", value: 90.0, swatch: Some([0x8a, 0x2a, 0x2a]) },
            MakeupOption { label: "金色", value: 100.0, swatch: Some([0xa8, 0x86, 0x46]) },
            MakeupOption { label: "银色", value: 110.0, swatch: Some([0xb2, 0xb6, 0xc0]) },
        ],
    },
    MakeupCategory {
        id: "windmill",
        label: "卧蚕",
        choice_key: "undereye_choice",
        degree_key: "undereye_degree",
        degree_label: "卧蚕程度",
        hidden_in_452: true,
        options: &[
            MakeupOption { label: "原图", value: 0.0, swatch: None },
            MakeupOption { label: "自然", value: 10.0, swatch: Some([0xdc, 0xc0, 0xb0]) },
            MakeupOption { label: "甜美", value: 20.0, swatch: Some([0xe2, 0xc4, 0xb6]) },
            MakeupOption { label: "无辜", value: 30.0, swatch: Some([0xe6, 0xc8, 0xbc]) },
            MakeupOption { label: "明亮", value: 40.0, swatch: Some([0xee, 0xd6, 0xc4]) },
            MakeupOption { label: "立体", value: 50.0, swatch: Some([0xd2, 0xb2, 0xa2]) },
            MakeupOption { label: "温柔", value: 60.0, swatch: Some([0xe0, 0xc2, 0xb8]) },
            MakeupOption { label: "清透", value: 70.0, swatch: Some([0xea, 0xd0, 0xc6]) },
            MakeupOption { label: "魅惑", value: 80.0, swatch: Some([0xc8, 0xa8, 0xa4]) },
            MakeupOption { label: "清新", value: 90.0, swatch: Some([0xe4, 0xcc, 0xc0]) },
            MakeupOption { label: "青春", value: 100.0, swatch: Some([0xe8, 0xca, 0xbe]) },
            MakeupOption { label: "优雅", value: 110.0, swatch: Some([0xd8, 0xbc, 0xb0]) },
        ],
    },
    MakeupCategory {
        id: "eyebrow",
        label: "眉毛",
        choice_key: "eyebrow_choice",
        degree_key: "eyebrow_degree",
        degree_label: "眉毛程度",
        hidden_in_452: true,
        options: &[
            MakeupOption { label: "原图", value: 0.0, swatch: None },
            MakeupOption { label: "标准", value: 10.0, swatch: Some([0x8a, 0x72, 0x62]) },
            MakeupOption { label: "原生", value: 20.0, swatch: Some([0x6e, 0x58, 0x4a]) },
            MakeupOption { label: "平眉", value: 30.0, swatch: Some([0x55, 0x42, 0x36]) },
            MakeupOption { label: "弯月", value: 40.0, swatch: Some([0x3e, 0x30, 0x28]) },
            MakeupOption { label: "英气", value: 50.0, swatch: Some([0x2e, 0x24, 0x1e]) },
            MakeupOption { label: "柳叶", value: 60.0, swatch: Some([0x4a, 0x3a, 0x30]) },
            MakeupOption { label: "剑眉", value: 70.0, swatch: Some([0x36, 0x2a, 0x22]) },
            MakeupOption { label: "野生", value: 80.0, swatch: Some([0x5a, 0x46, 0x3a]) },
            MakeupOption { label: "短粗", value: 90.0, swatch: Some([0x40, 0x32, 0x2a]) },
            MakeupOption { label: "自然", value: 100.0, swatch: Some([0x62, 0x4e, 0x42]) },
            MakeupOption { label: "气质", value: 110.0, swatch: Some([0x32, 0x28, 0x22]) },
        ],
    },
];

#[allow(dead_code)]
pub fn choices_of(param: &str) -> Option<&'static [MakeupOption]> {
    MAKEUP_CATEGORIES.iter().find(|c| c.choice_key == param).map(|c| c.options)
}

/// Hair color choices matching `lumacore::makeup::HAIR_LAB_OFFSETS` (0, 10..=100).
pub const HAIR_COLOR_OPTIONS: &[(&str, f32)] = &[
    ("原图", 0.0),
    ("黑茶", 10.0),
    ("冷棕", 20.0),
    ("深棕", 30.0),
    ("栗棕", 40.0),
    ("摩卡", 50.0),
    ("焦糖", 60.0),
    ("暖棕", 70.0),
    ("蜜茶", 80.0),
    ("金棕", 90.0),
    ("亚麻", 100.0),
];

/// Alternate names found in imported projects. Do not expose these as separate sliders.
pub const ALIASES: &[(&str, &str)] = &[
    ("whitening_eyes_value", "whitening_eyes"),
    ("eyebrow_value", "eyebrow_choice"),
    ("eyemakeup_value", "eyemakeup_choice"),
    ("eyeliner_value", "eyeliner_choice"),
    ("eyelash_value", "eyelash_choice"),
    ("pupil_value", "pupil_choice"),
    ("undereye_value", "undereye_choice"),
    ("blush_value", "blush_choice"),
    ("lipstick_value", "lipstick_choice"),
    ("hair_color_value", "hair_color_choice"),
];

pub fn canonical(name: &str) -> &str {
    if name == "sewn_c" { return "sewen_c"; }
    ALIASES.iter().find(|(alias,_)| *alias == name).map_or(name, |t| t.1)
}

/// Sparse controls can be explicitly set to zero. Consult a legacy alias only if
/// there is no canonical value, matching the renderer's precedence.
pub fn current(params: &crate::params::Params, name: &str) -> f32 {
    let key = canonical(name);
    let read = |k: &str| params.other.get(k).and_then(|v| v.as_f64()).map(|n| n as f32);
    if crate::groups::group_of(key).is_some_and(|g| g < 14) {
        read(key).or_else(|| ALIASES.iter().find(|(_,to)| *to == key).and_then(|(from,_)| read(from)))
            .unwrap_or_else(|| default_of(key).unwrap_or(0.0))
    } else {
        params.get_f32(key)
    }
}

/// Discrete controls, shared by the panel, JSON schema and request validator.
pub fn choices(name: &str) -> Option<Vec<f32>> {
    let key = canonical(name);
    Some(match key {
        "color_match_use_regions" => vec![0., 1.],
        "bg_focus_mode" => vec![0., 1., 2., 3.],
        "bg_bokeh_shape" => vec![0., 1., 2., 3., 4.],
        "idphoto_bg_color" => crate::bg::BG_PRESETS.iter().map(|(id,_,_)|*id as f32).collect(),
        "hair_color_choice" => HAIR_COLOR_OPTIONS.iter().map(|(_,v)| *v).collect(),
        _ => choices_of(key)?.iter().map(|m| m.value).collect(),
    })
}
