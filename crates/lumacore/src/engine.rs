//! The processing pipeline and its incremental rule.
//!
//! The original app splits its parameters into groups and recomputes from the smallest group
//! whose parameters changed; the output of every earlier group is reused from a cache. This is
//! the same rule on groups 14 to 21:
//!
//! | group | step |
//! |---|---|
//! | 14 | 滤镜 (.cube colour table) |
//! | 15 | 基础调色 (camera raw tables) |
//! | 16 | 曲线 |
//! | 17 | HSL |
//! | 18 | 颜色分级 |
//! | 19 | 细节 |
//! | 20 | 效果 |
//! | 21 | 校准 |
//! | 22 | 局部调色 |
//!
//! Groups 1 to 13 need the vendor's models; [crate::params::Params] carries them unchanged and
//! they are reported through [Engine::unsupported] instead of being processed.

use std::sync::{Arc, Weak};

use rayon::prelude::*;

use crate::{
    zrdn,
    hair,
    eyes,
    bg,
    body,
    color_match,
    makeup,
    blemish,
    reduce,
    calibration,
    camera_raw,
    cube::CubeLut,
    curves,
    effects,
    grade,
    groups,
    hsl,
    image::{clamp01, clamp255, ImageF},
    liquify::{self, Liquify},
    reshape::{self, Anchors},
    params::{Curves16, Params},
    skin,
};

/// Everything the pipeline needs besides the parameters.
#[derive(Clone, Default)]
pub struct Assets {
    pub working_space: crate::io::ColorSpace,
    /// The colour table selected in 滤镜; shared so the engine can tell whether it changed.
    pub cube: Option<Arc<CubeLut>>,
    /// 质感磨皮的模型（zrdn_zg）；没有就退回经典近似。
    pub texture_model: Option<Arc<std::path::PathBuf>>,
    /// 碎发的模型（suif_xf）；没有就跳过碎发。
    pub hair_model: Option<Arc<std::path::PathBuf>>,
    /// 人脸网格模型（478 点）；有就用网格点位算妆容/染发区域，没有退回颜色估算。
    pub facemesh_model: Option<Arc<std::path::PathBuf>>,
    /// 证件照换背景的模型（bgclxc）；没有就跳过第 4 组。
    pub bg_model: Option<Arc<std::path::PathBuf>>,
    /// 第 3 组 AI 仿色的参考图；没有就跳过该组。
    pub reference: Option<Arc<ImageF>>,
}

/// Runs one group on an image. None means the group leaves its input unchanged.
pub fn apply_group(
    group: u8,
    img: &ImageF,
    params: &Params,
    cube: Option<&CubeLut>,
    scale: f32,
) -> Result<Option<ImageF>, String> {
    apply_group_with(group, img, params, cube, scale, None, None, None, None, None, None)
}

/// 同 `apply_group`，但可以带上厂商模型（质感磨皮用 zrdn_zg）。
pub fn apply_group_with(
    group: u8,
    img: &ImageF,
    params: &Params,
    cube: Option<&CubeLut>,
    scale: f32,
    texture_model: Option<&std::path::Path>,
    hair_model: Option<&std::path::Path>,
    anchors: Option<&Anchors>,
    facemesh_model: Option<&std::path::Path>,
    bg_model: Option<&std::path::Path>,
    reference: Option<&ImageF>,
) -> Result<Option<ImageF>, String> {
    apply_group_cached(group, img, params, cube, scale, texture_model, hair_model, anchors, facemesh_model, bg_model, reference, crate::io::ColorSpace::Srgb, None)
}

fn cached_face_box(img: &ImageF, anchors: Option<&Anchors>, features: &mut Option<&mut PreviewFeatures>) -> [f32; 4] {
    let detected = if let Some(f) = features.as_deref_mut() {
        *f.face_box.get_or_insert_with(|| detect_face_box(img))
    } else {
        detect_face_box(img)
    };
    detected.unwrap_or_else(|| face_box(anchors))
}

fn cached_mesh_landmarks(
    img: &ImageF,
    face: [f32; 4],
    model: Option<&std::path::Path>,
    features: &mut Option<&mut PreviewFeatures>,
) -> Option<Vec<[f32; 2]>> {
    if let Some(f) = features.as_deref_mut() {
        if let Some(lm) = &f.landmarks {
            return lm.clone();
        }
        let computed = mesh_landmarks(img, face, model);
        f.landmarks = Some(computed.clone());
        computed
    } else {
        mesh_landmarks(img, face, model)
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_group_cached(
    group: u8,
    img: &ImageF,
    params: &Params,
    cube: Option<&CubeLut>,
    scale: f32,
    texture_model: Option<&std::path::Path>,
    hair_model: Option<&std::path::Path>,
    anchors: Option<&Anchors>,
    facemesh_model: Option<&std::path::Path>,
    bg_model: Option<&std::path::Path>,
    reference: Option<&ImageF>,
    working:crate::io::ColorSpace,
    mut features: Option<&mut PreviewFeatures>,
) -> Result<Option<ImageF>, String> {
    match group {
        1 => {
            // 原版 `reduce_*` 三项（黑眼圈 / 额头纹 / 法令纹）是 dlib-68 + 几何区域图 +
            // 内容自适应强度图，且量级极小：5 张语料上 mean 0.003–0.018、px(≥3) 24–6308、
            // max 3–100（其中 13f79f 的 100 是法令纹区域里一颗被彻底抹掉的深红痘）。
            // 这三项在 `reduce` 模块里单独实现（区域 + 单向补亮暗部 + 单像素封顶）；
            let mut b = blemish::Blemish::from_params(params);
            // Keep wrinkle strength per anatomical region, separate from spot removal.
            let forehead = b.wrinkles[0] / 100.0;
            let folds = b.wrinkles[3] / 100.0;
            let regions = [1, 2, 4, 5].map(|i| clamp01(b.wrinkles[i] / 100.));
            b.wrinkles = [0.; 6];
            let mut cur = blemish::apply(img, &b);
            if regions != [0.; 4] && facemesh_model.is_some() {
                if let Some(lm) = crate::portrait::detect(img, facemesh_model, anchors.map(|a| a.nose))? {
                    if let Some(out) = crate::portrait::soften_lines(cur.as_ref().unwrap_or(img), &lm, regions) {
                        cur = Some(out);
                    }
                }
            }

            // Directional forehead repair requires an actual mesh, not a
            // fallback face box in a landscape. Keep other wrinkle paths independent.
            if let Some(mesh)=facemesh_model.filter(|_|forehead>0.) {
                if let Some(anchor)=anchors {
                    if let Some(lm)=crate::portrait::detect(img,Some(mesh),Some(anchor.nose))? {
                        crate::texture::soften_forehead(cur.get_or_insert_with(||img.clone()),&lm,forehead);
                    }
                } else {
                    // With no explicit target the global slider must cover
                    // the group, even when the largest face is on the right.
                    let detector=crate::face::default_model().ok_or("额纹处理缺少人脸检测模型")?;
                    let detections=crate::face::detect_faces(img,&detector)?;
                    let max_area=detections.iter().map(|f|f.bbox[2]*f.bbox[3]).fold(0.,f32::max);
                    for face in detections.iter()
                        .filter(|f| f.score>=0.73 && f.bbox[2]*img.w as f32>=35. && f.bbox[3]*img.h as f32>=35.
                            && f.bbox[2]*f.bbox[3]>=0.32*max_area).take(12) {
                        let lm=crate::facemesh::landmarks(img,face.bbox,mesh)?;
                        // Distant spectators should not acquire an edit merely
                        // because the original has more pixels than its preview.
                        if detections.len()>1 && crate::texture::Frame::new(img,&lm)
                            .is_none_or(|f|f.span<0.019*img.w.max(img.h) as f32){continue;}
                        crate::texture::soften_forehead(cur.get_or_insert_with(||img.clone()),&lm,forehead);
                    }
                }
            }
            let dark = num(params, &["reduce_dark_circles"]) / 100.0;
            if dark > 0.0 || folds > 0.0 {
                let face = cached_face_box(img, anchors, &mut features);
                if let Some(lm) = cached_mesh_landmarks(img, face, facemesh_model, &mut features) {
                    if let Some(f68) = reduce::Frame68::from_facemesh(&lm, img.w, img.h) {
                        for (item, amount) in [
                            (reduce::Item::DarkCircles, dark),
                            (reduce::Item::NasolabialFolds, folds),
                        ] {
                            if amount <= 0.0 {
                                continue;
                            }
                            let base = cur.as_ref().unwrap_or(img);
                            let mask = item.mask_with_img(&f68, base);
                            let mut recipe = item.recipe();
                            recipe.gain *= amount;
                            if let Some(out) = reduce::apply(base, &mask, recipe) {
                                cur = Some(out);
                            }
                        }
                    }
                }
            }

            if let Some(out) = crate::cloth::apply(cur.as_ref().unwrap_or(img), params)? {
                cur = Some(out);
            }

            // 碎发：模型给「碎发掩膜 + 抹掉后的图」，按滑杆混合
            let strength = params
                .other
                .get("stray_hairs")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32
                / 100.0;
            if strength <= 0.0 {
                return Ok(cur);
            }
            // For flyaways use a portrait alpha matte first. An optional
            // background repair model can otherwise mask the strand itself.
            let portrait_matte=bg::matte_model();
            let guard_model=portrait_matte.as_deref().or(bg_model);
            if let Some(model)=guard_model.filter(|_|crate::local::segmentation_model().is_some()){
                let base=cur.as_ref().unwrap_or(img);
                let parts=crate::local::hair_and_background(base)?;
                let zone=|x,y|parts(x,y)[0];
                let mut matte=crate::bg::person_mask(base,model)?;
                for (i,weight) in matte.iter_mut().enumerate(){
                    if *weight<0.84{
                        let clothing=parts((i%base.w)as f32+0.5,(i/base.w)as f32+0.5)[1];
                        *weight=weight.max(crate::color::smoothstep(0.07,0.45,clothing));
                    }
                }
                let faces=if let Some(path)=crate::face::default_model(){
                    crate::face::detect_faces(&base.fit_within(1100),&path)?.into_iter().map(|d|d.bbox).collect::<Vec<_>>()
                }else{Vec::new()};
                return Ok(crate::flyaway::refine_guarded(base,&matte,&zone,strength,&faces).or(cur));
            }
            let Some(model) = hair_model else {
                let base=cur.as_ref().unwrap_or(img);
                let Some(model)=guard_model else{return Ok(cur)};
                let mask=bg::person_mask(base,model)?;
                let mut repaired=base.clone();
                crate::hair::clean_edges(base,&mut repaired,&mask,strength,true);
                return Ok(Some(repaired));
            };
            let base = cur.unwrap_or_else(|| img.clone());
            match hair::stray_hairs(&base, model) {
                Ok((mask, fill)) => Ok(hair::apply_stray_hairs(&base, &mask, &fill, strength).or(Some(base))),
                Err(_) => Ok(Some(base)),
            }
        }
        2 => {
            let s = skin::Skin::from_params(params);
            let residual = skin_model_residual(img, &s, texture_model);
            if s.is_identity() { return Ok(None); }
            skin::apply_frame(std::borrow::Cow::Borrowed(img), &s, residual.as_deref()).map(Some)
        }
        3 => {
            let m = color_match::Match {
                strength: num(params, &["color_match_strength"]),
                tone: crate::spec::current(params,"color_match_tone"),
                color: crate::spec::current(params,"color_match_color"),
                regions: crate::spec::current(params,"color_match_use_regions") > 0.0,
            };
            color_match::render_in(img, params.color_profile.as_ref(), reference, &m, working)
        }
        4 => {
            let choice = num(params, &["idphoto_bg_color"]) as u32;
            let opacity = params.other.get("idphoto_opacity").and_then(|v| v.as_f64()).unwrap_or(100.) as f32;
            let edge = crate::spec::current(params,"idphoto_edge");
            let blemish = num(params, &["bg_blemish_strength"]);
            if (choice == 0 || opacity <= 0.) && blemish <= 0.0 {
                return bg::lens_blur(img, bg_model, params);
            }
            let Some(model) = bg_model else { return Ok(None) };
            let mut cur = std::borrow::Cow::Borrowed(img);
            if blemish > 0.0 {
                let (person, repair) = bg::analyze(img, model)?;
                if let Some(o) = bg::clean_background(img, &person, &repair, blemish) {
                    cur = std::borrow::Cow::Owned(o);
                }
            }
            // 换底色：choice==0 表示原图不换底；opacity 未填时默认 100
            if choice > 0 && opacity > 0. {
                if let Some(colour) = bg::preset(choice) {
                    let person = bg::person_mask(img, model)?;
                    if let Some(o) = bg::replace_background(&cur, &person, colour, edge, opacity) {
                        cur = std::borrow::Cow::Owned(o);
                    }
                }
            }
            if let Some(soft) = bg::lens_blur(&cur, bg_model, params)? {
                return Ok(Some(soft));
            }
            Ok(match cur { std::borrow::Cow::Owned(result) => Some(result), _ => None })
        }
        5 => {
            let amount = num(params, &["whitening_eyes", "whitening_eyes_value"]);
            let red = num(params, &["remove_red_eyes"]);
            let refine = crate::portrait::active(params);
            if amount <= 0.0 && red <= 0.0 && !refine {
                return Ok(None);
            }
            let lm = if refine {
                if let Some(cached) = features.as_ref().and_then(|f| f.portrait_mesh.as_ref()) {
                    cached.clone()
                } else {
                    let found = crate::portrait::detect(img, facemesh_model, anchors.map(|a| a.nose))?;
                    if let Some(f) = features.as_mut() { f.portrait_mesh = Some(found.clone()); }
                    found
                }
            } else {
                let face = cached_face_box(img, anchors, &mut features);
                cached_mesh_landmarks(img, face, facemesh_model, &mut features)
            };
            let Some(lm) = lm else { return Ok(None) };
            let mut cur = crate::portrait::apply(img, &lm, params);
            if let Some(o) = eyes::remove_red_eyes(cur.as_ref().unwrap_or(img), &lm, red) {
                cur = Some(o);
            }
            if let Some(o) = eyes::whiten_eyes(cur.as_ref().unwrap_or(img), &lm, amount) {
                cur = Some(o);
            }
            Ok(cur)
        }
        6 => {
            let pair = |c: &[&str], d: &str| (num(params, c), crate::spec::current(params,d));
            let (eyebrow_c, eyebrow_d) = pair(&["eyebrow_choice", "eyebrow_value"], "eyebrow_degree");
            let (eye_c, eye_d) = pair(&["eyemakeup_choice", "eyemakeup_value"], "eyemakeup_degree");
            let (liner_c, liner_d) = pair(&["eyeliner_choice", "eyeliner_value"], "eyeliner_degree");
            let (lash_c, lash_d) = pair(&["eyelash_choice", "eyelash_value"], "eyelash_degree");
            let (pupil_c, pupil_d) = pair(&["pupil_choice", "pupil_value"], "pupil_degree");
            let (under_c, under_d) = pair(&["undereye_choice", "undereye_value"], "undereye_degree");
            let (blush_c, blush_d) = pair(&["blush_choice", "blush_value"], "blush_degree");
            let (lip_c, lip_d) = pair(&["lipstick_choice", "lipstick_value"], "lipstick_degree");
            if ![(eyebrow_c, eyebrow_d), (eye_c, eye_d), (liner_c, liner_d), (lash_c, lash_d), (pupil_c, pupil_d), (under_c, under_d), (blush_c, blush_d), (lip_c, lip_d)]
                .into_iter()
                .any(|(c, d)| c > 0.0 && d > 0.0)
            {
                return Ok(None);
            }
            let face = cached_face_box(img, anchors, &mut features);
            let lm = cached_mesh_landmarks(img, face, facemesh_model, &mut features);
            let (w, h) = (img.w, img.h);
            let mut cur = std::borrow::Cow::Borrowed(img);
            let set = |cur: &mut std::borrow::Cow<'_, ImageF>, o: Option<ImageF>| {
                if let Some(next) = o {
                    *cur = std::borrow::Cow::Owned(next);
                }
            };
            if let Some(l) = lm.as_ref() {
                if eyebrow_c > 0.0 && eyebrow_d > 0.0 {
                    let m = makeup::brows_mask_soft_from(l, w, h);
                    let o = makeup::apply_brow(&cur, &m, eyebrow_c, eyebrow_d);
                    set(&mut cur, o);
                }
                // A texture pack can cover only some styles. Resolve each
                // selected style independently before falling back to its tint.
                type MaskFn = fn(&[[f32; 2]], usize, usize) -> Vec<f32>;
                type ApproxFn = fn(&ImageF, &[f32], f32, f32) -> Option<ImageF>;
                let eye_items: [(&str, f32, f32, MaskFn, ApproxFn); 5] = [
                    ("eyemakeup", eye_c, eye_d, makeup::eyeshadow_mask_from, makeup::apply_eyeshadow),
                    ("eyeliner", liner_c, liner_d, makeup::eyeliner_mask_from, makeup::apply_eyeliner),
                    ("eyelash", lash_c, lash_d, makeup::eyelash_mask_from, makeup::apply_eyelash),
                    ("pupil", pupil_c, pupil_d, makeup::iris_tint_mask, makeup::apply_iris),
                    ("undereye", under_c, under_d, makeup::undereye_mask_from, makeup::apply_undereye_style),
                ];
                for (kind, c, d, mask_fn, approx_fn) in eye_items {
                    if c > 0.0 && d > 0.0 {
                        let out = makeup::apply_eye_patch(&cur, l, kind, c, d).or_else(|| {
                            let m = mask_fn(l, w, h);
                            approx_fn(&cur, &m, c, d)
                        });
                        set(&mut cur, out);
                    }
                }
                if blush_c > 0.0 && blush_d > 0.0 {
                    let out = makeup::apply_blush_patch(&cur, l, blush_c, blush_d).or_else(|| {
                        let m = makeup::blush_mask_from(l, w, h);
                        makeup::apply_blush(&cur, &m, blush_c, blush_d)
                    });
                    set(&mut cur, out);
                }
            }
            if lip_c > 0.0 && lip_d > 0.0 {
                let m = lm.as_ref().map(|l| makeup::lips_mask_from(l, w, h)).unwrap_or_else(|| makeup::lips_mask(img, face));
                let o = makeup::apply_lipstick(&cur, &m, lip_c, lip_d);
                set(&mut cur, o);
            }
            Ok(match cur {
                std::borrow::Cow::Owned(out) => Some(out),
                std::borrow::Cow::Borrowed(_) => None,
            })
        }
        7 => {
            let choice = num(params, &["hair_color_choice", "hair_color_value"]);
            let degree = crate::spec::current(params,"hair_color_degree");
            if choice <= 0.0 || degree <= 0.0 {
                return Ok(None);
            }
            let face = cached_face_box(img, anchors, &mut features);
            let mask = cached_mesh_landmarks(img, face, facemesh_model, &mut features)
                .map(|lm| makeup::hair_mask_from(&lm, img, img.w, img.h))
                .unwrap_or_else(|| makeup::hair_mask(img, face));
            Ok(makeup::apply_hair_colour(img, &mask, choice, degree))
        }
        8 => {
            let b = body::Body {
                leg: num(params, &["leg_thin"]),
                waist: num(params, &["waist_shin"]),
                arm: num(params, &["arm_thin"]),
            };
            if b.is_identity() {
                return Ok(None);
            }
            // 有人物掩膜就用轮廓决定每行中心与宽度；没有就退化成居中椭圆
            let mask = bg_model.and_then(|m| bg::analyze(img, m).ok()).map(|(person, _)| person);
            // 下巴以下才允许收窄；拿不到关键点时退回按人物上沿推算
            let face = cached_face_box(img, anchors, &mut features);
            let chin = cached_mesh_landmarks(img, face, facemesh_model, &mut features)
                .and_then(|lm| lm.get(152).map(|p| p[1]))
                .unwrap_or(face[1] + face[3] * 0.98);
            // 真实姿态点位：腰/腿/臂的区间来自髋、膝、肩、腕，而不是整幅图的比例
            let pose = pose_landmarks(img);
            Ok(body::slim(img, mask.as_deref(), &b, Some(chin), pose.as_deref()))
        }
        14 => Ok(cube.filter(|_| params.cube_intensity > 0.0).map(|c| {
            let t=clamp01(params.cube_intensity / 100.0);
            if working==crate::io::ColorSpace::Srgb {return c.apply(img,t);}
            let coords=crate::working_rgb::Coordinates::new(working);
            let mut out=img.clone_par();
            out.par_px_mut().for_each(|p|p.copy_from_slice(&coords.lut([p[0],p[1],p[2]],c,t)));
            out
        })),
        15 => {
            let basic = params.basic();
            if basic.is_identity() {
                return Ok(None);
            }
            let stats = basic.needs_stats().then(|| camera_raw::compute_stats(img));
            Ok(camera_raw::process(img, &basic, stats))
        }
        16 => match params.curves()? {
            Some(Curves16::State(c)) => Ok(c.luts().map(|t| curves::apply(img, &t))),
            Some(Curves16::Tables(t)) => Ok(Some(curves::apply(img, &t))),
            None => Ok(None),
        },
        17 => Ok(hsl::apply(img, &params.hsl())),
        18 => Ok(grade::apply(img, &params.grade()?)),
        19 => {
            let mut result = params.detail().apply(img, scale);
            if params.detail_texture != 0.0 || params.detail_moire > 0.0 {
                crate::detail::texture_and_moire(result.get_or_insert_with(|| img.clone_par()), params, scale);
            }
            Ok(result)
        }
        20 => {
            let mut out = params.effects().apply(img, scale);
            if crate::lighting::active(params) {
                crate::lighting::apply_all(out.get_or_insert_with(|| img.clone_par()), params,
                    facemesh_model, bg_model, anchors.map(|a|a.nose), reference)?;
            }
            Ok(out)
        }
        21 => Ok(calibration::apply(img, &params.calibration())),
        groups::LOCAL_ADJUSTMENTS => composite(img, params, bg_model, &mut None, working),
        g => Err(format!("分组 {g}（{}）不在这套引擎的处理范围内", groups::name_of(g))),
    }
}

/// 从五官锚点推一个粗略的人脸框（归一化 x, y, w, h）；没有锚点时用居中人像的默认值。
fn face_box(anchors: Option<&Anchors>) -> [f32; 4] {
    let a = anchors.copied().unwrap_or_default();
    let eye_y = (a.left_eye[1] + a.right_eye[1]) * 0.5;
    let cx = (a.left_eye[0] + a.right_eye[0]) * 0.5;
    let eye_d = (a.right_eye[0] - a.left_eye[0]).abs().max(0.02);
    let chin = a.chin[1];
    let top = eye_y - 0.62 * (chin - eye_y);
    let bottom = chin + 0.10 * (chin - eye_y);
    let half = eye_d * 0.95;
    [cx - half, top, half * 2.0, bottom - top]
}

/// 先试 YuNet 的真实人脸框，取不到再用锚点推的近似框。
fn detect_face_box(img: &ImageF) -> Option<[f32; 4]> {
    let model = crate::face::default_model()?;
    let d = crate::face::detect_face(img, &model).ok().flatten()?;
    Some(d.bbox)
}

/// 有网格模型就算 478 点，没有就返回 None（调用方退回颜色估算）。
fn mesh_landmarks(img: &ImageF, face: [f32; 4], model: Option<&std::path::Path>) -> Option<Vec<[f32; 2]>> {
    let m = model?;
    crate::facemesh::landmarks(img, face, m).ok()
}

/// 第 8 组的人体姿态点位（33 点，像素坐标）。模型缺失/推理失败时返回 None，
/// `body::slim` 会退回原来的掩膜行剖面；不会拿假点去形变。
fn pose_landmarks(img: &ImageF) -> Option<Vec<[f32; 3]>> {
    #[cfg(feature = "ort")]
    {
        let (model, detector) = crate::pose::default_models()?;
        match crate::pose::landmarks(img, &model, &detector) {
            Ok(lm) => Some(lm),
            Err(e) => {
                eprintln!("[pose] 警告：姿态推理失败，第 8 组退回掩膜行剖面：{e}");
                None
            }
        }
    }
    #[cfg(not(feature = "ort"))]
    {
        let _ = img;
        None
    }
}

/// 参数表里第一个存在的数值键。
fn num(params: &Params, keys: &[&str]) -> f32 {
    keys.iter()
        .find_map(|k| params.other.get(*k).and_then(|v| v.as_f64()))
        .unwrap_or(0.0) as f32
}

/// 没有人工锚点时，用 478 点网格现算一套（第 9 组）。
///
/// 原版靠 MediaPipe 关键点自动定位；CLI / 批处理路径下 `project.anchors` 为空，
/// 以前整组直接跳过，现在退回到网格算出来的锚点。
fn derive_anchors_cached(
    img: &ImageF,
    facemesh_model: Option<&std::path::Path>,
    features: &mut PreviewFeatures,
) -> Option<Anchors> {
    let face = *features.face_box.get_or_insert_with(|| detect_face_box(img));
    let face = face?;
    let lm = if let Some(cached) = &features.landmarks {
        cached.clone()
    } else {
        let computed = mesh_landmarks(img, face, facemesh_model);
        features.landmarks = Some(computed.clone());
        computed
    };
    if let Some(a) = lm.as_deref().and_then(Anchors::from_landmarks) {
        return Some(a);
    }
    Some(Anchors::from_box(face))
}

/// 第 9 组的一次执行结果（只有形变，**不再跟原版那半个像素的整幅重采样**）。
///
/// 原版只要第 9 组跑起来就按半像素重采样整幅图（整幅图 ≈ 2×2 均值），这一项占它改动量的
/// 62–90%，但它不是人脸形变，只是原版的实现缺陷（画面变糊、细节丢失）。跟着做只会让输出
/// 更糟，所以这里不再复刻；判据改用位移场（见 `tmp/fix_g9/`）。
/// 幅度标定也改由 `reshape::strokes` 按滑杆逐个给（实测原版每个滑杆的峰值位移），
/// 不再需要这个组级总增益。
fn reshape_group(img: &ImageF, params: &Params, anchors: Option<&Anchors>) -> Option<ImageF> {
    let strokes = anchors
        .map(|a| reshape::strokes(params, a, [img.w as f32, img.h as f32]))
        .unwrap_or_default();
    if strokes.is_empty() {
        return None;
    }
    liquify::apply(img, &Liquify { pushes: strokes, ..Default::default() })
}

fn skin_model_residual(img: &ImageF, s: &skin::Skin, model: Option<&std::path::Path>) -> Option<Vec<f32>> {
    model.filter(|_| s.texture_smooth > 0.0).and_then(|m| {
        let mask = skin::skin_mask(img, ((img.w.max(img.h) as f32) / 3000.0).max(0.05));
        zrdn::texture_residual(img, &mask, m).ok()
    })
}

/// Processes a whole image once, for export.
pub fn process(img: &ImageF, params: &Params, assets: &Assets, scale: f32, liquify: &Liquify, anchors: Option<&Anchors>) -> Result<ImageF, String> {
    process_cow(std::borrow::Cow::Borrowed(img), params, assets, scale, liquify, anchors, false)
        .map(std::borrow::Cow::into_owned)
}

pub(crate) fn process_cow<'a>(
    mut cur: std::borrow::Cow<'a, ImageF>, params: &Params, assets: &Assets, scale: f32,
    liquify: &Liquify, anchors: Option<&Anchors>, reuse_owned_skin: bool,
) -> Result<std::borrow::Cow<'a, ImageF>, String> {
    debug_assert_eq!(groups::PROCESSED, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22]);
    let mut features = PreviewFeatures::default();
    let derived = match anchors {
        Some(a) => Some(*a),
        None if reshape::is_identity(params) => None,
        None => derive_anchors_cached(&cur, assets.facemesh_model.as_deref().map(|p| p.as_path()), &mut features),
    };
    for &group in &[1u8, 2, 3, 4, 5, 6, 7, 8, 9, 13] {
        if group == 13 {
            if let Some(out) = liquify::try_apply(&cur, liquify)? {
                cur = std::borrow::Cow::Owned(out);
            }
            continue;
        }
        if group == 9 {
            if let Some(out) = reshape_group(&cur, params, derived.as_ref()) {
                cur = std::borrow::Cow::Owned(out);
            }
            continue;
        }
        if group == 2 && reuse_owned_skin {
            cur = match cur {
                std::borrow::Cow::Owned(img) => {
                    let s = skin::Skin::from_params(params);
                    let residual = skin_model_residual(&img, &s, assets.texture_model.as_deref().map(|p| p.as_path()));
                    std::borrow::Cow::Owned(skin::apply_frame(std::borrow::Cow::Owned(img), &s, residual.as_deref())?)
                }
                std::borrow::Cow::Borrowed(_) => cur,
            };
            if matches!(cur, std::borrow::Cow::Owned(_)) {
                continue;
            }
        }
        if let Some(out) = apply_group_cached(
            group, &cur, params, assets.cube.as_deref(), scale,
            assets.texture_model.as_deref().map(|p| p.as_path()),
            assets.hair_model.as_deref().map(|p| p.as_path()),
            anchors,
            assets.facemesh_model.as_deref().map(|p| p.as_path()),
            assets.bg_model.as_deref().map(|p| p.as_path()),
            assets.reference.as_deref(),
            assets.working_space,
            Some(&mut features),
        )? {
            cur = std::borrow::Cow::Owned(out);
        }
    }

    // Fused single-pass pixel pipeline for groups 14..=18 (and 20..=21 when G19 Detail is identity).
    let coords=crate::working_rgb::Coordinates::new(assets.working_space);
    let g14 = assets.cube.as_deref().filter(|_| params.cube_intensity > 0.0).map(|c| (c, clamp01(params.cube_intensity / 100.0)));
    let basic = params.basic();
    let g15 = if basic.is_identity() {
        None
    } else {
        let stats = basic.needs_stats().then(|| {
            if let Some((cube, t)) = g14 {
                camera_raw::compute_stats_mapped(&cur, |p| coords.lut(p, cube, t))
            } else {
                camera_raw::compute_stats(&cur)
            }
        });
        camera_raw::prepare(&cur, &basic, stats)
    };
    let g16 = match params.curves()? {
        Some(Curves16::State(c)) => c.luts().and_then(|t| curves::compose_luts(&t)),
        Some(Curves16::Tables(t)) => curves::compose_luts(&t),
        None => None,
    };
    let hsl_cfg = params.hsl();
    let g17 = (!hsl_cfg.is_identity()).then(|| hsl_cfg.luts());
    let g18 = grade::PreparedGrade::new(&params.grade()?);
    let detail_cfg = params.detail();
    let g19_active = !detail_cfg.is_identity() || params.detail_texture != 0.0 || params.detail_moire > 0.0;
    let g20 = effects::grain_sd(&params.effects().grain);
    let g21 = calibration::PreparedCalibration::new(&params.calibration());

    let any_14_18 = g14.is_some() || g15.is_some() || g16.is_some() || g17.is_some() || g18.is_some();
    let any_20_21 = g20.is_some() || g21.is_some();
    let light_active = crate::lighting::active(params);
    let fuse_all = !g19_active && !light_active && (any_14_18 || any_20_21);

    let ensure_owned_par = |c: &mut std::borrow::Cow<'_, ImageF>| {
        if let std::borrow::Cow::Borrowed(img) = c {
            *c = std::borrow::Cow::Owned(img.clone_par());
        }
    };

    let apply_14_18 = |mut p: [f32; 3]| -> [f32; 3] {
        if let Some((cube, t)) = g14 {
            p = coords.lut(p, cube, t);
        }
        if let Some(lut) = g15.as_deref() {
            let c = camera_raw::lookup33(lut, p);
            p = [clamp01(c[0]), clamp01(c[1]), clamp01(c[2])];
        }
        if let Some(c16) = &g16 {
            p = [
                c16[0][clamp255(p[0]) as usize],
                c16[1][clamp255(p[1]) as usize],
                c16[2][clamp255(p[2]) as usize],
            ];
        }
        if let Some(h) = &g17 {
            p = hsl::apply_pixel(p, &h[0], &h[1], &h[2]);
        }
        if let Some(pg) = &g18 {
            p = pg.apply_pixel(p);
        }
        p
    };
    let apply_20_21 = |x: u32, y: u32, mut p: [f32; 3]| -> [f32; 3] {
        if let Some(sd) = g20 {
            let n = effects::grain_delta(x, y, sd);
            p = [clamp01(p[0] + n), clamp01(p[1] + n), clamp01(p[2] + n)];
        }
        if let Some(pc) = &g21 {
            p = pc.apply_pixel(p);
        }
        p
    };

    if fuse_all {
        ensure_owned_par(&mut cur);
        cur.to_mut().par_rows_mut().enumerate().for_each(|(y, row)| {
            for (x, px) in row.chunks_exact_mut(3).enumerate() {
                let p = apply_20_21(x as u32, y as u32, apply_14_18([px[0], px[1], px[2]]));
                px.copy_from_slice(&p);
            }
        });
    } else {
        if any_14_18 {
            ensure_owned_par(&mut cur);
            cur.to_mut().par_px_mut().for_each(|px| px.copy_from_slice(&apply_14_18([px[0], px[1], px[2]])));
        }
        if g19_active {
            ensure_owned_par(&mut cur);
            detail_cfg.apply_in_place(cur.to_mut(), scale);
            crate::detail::texture_and_moire(cur.to_mut(), params, scale);
        }
        if light_active {
            ensure_owned_par(&mut cur);
            if let Some(sd) = g20 {
                cur.to_mut().par_rows_mut().enumerate().for_each(|(y,row)| {
                    for (x,px) in row.chunks_exact_mut(3).enumerate() {
                        let n=effects::grain_delta(x as u32,y as u32,sd);
                        for c in px { *c=clamp01(*c+n); }
                    }
                });
            }
            crate::lighting::apply_all(cur.to_mut(), params,
                assets.facemesh_model.as_deref().map(|p|p.as_path()), assets.bg_model.as_deref().map(|p|p.as_path()),
                anchors.map(|a|a.nose), assets.reference.as_deref())?;
            if let Some(pc) = &g21 {
                cur.to_mut().par_px_mut().for_each(|px| {
                    px.copy_from_slice(&pc.apply_pixel([px[0],px[1],px[2]]));
                });
            }
        } else if any_20_21 {
            ensure_owned_par(&mut cur);
            cur.to_mut().par_rows_mut().enumerate().for_each(|(y, row)| {
                for (x, px) in row.chunks_exact_mut(3).enumerate() {
                    let p = apply_20_21(x as u32, y as u32, [px[0], px[1], px[2]]);
                    px.copy_from_slice(&p);
                }
            });
        }
    }
    let model = assets.bg_model.as_deref().map(|p| p.as_path());
    let (grade, protected) = grade_and_lock(&cur, params, model)?;
    crate::local::apply_in(&mut cur, &params.local_layers, model, &mut None, assets.working_space)?;
    crate::layers::apply_in(&mut cur,&params.image_layers,assets.working_space)?;
    crate::looks::finish(&mut cur, grade, protected.as_deref())?;
    Ok(cur)
}

fn grade_and_lock<'a>(img:&ImageF,p:&'a Params,model:Option<&std::path::Path>)
    ->Result<(Option<&'a crate::looks::Grade>,Option<Vec<u8>>),String>
{
    let Some(grade)=p.smart_grade.as_ref().filter(|g|g.strength>0) else{return Ok((None,None))};
    if p.local_layers.iter().any(|l|l.preview_mask || l.preview_depth){return Ok((None,None))}
    grade.validate()?;
    Ok((Some(grade),crate::looks::protection(img,&p.local_layers,model)?))
}

fn composite(img:&ImageF,p:&Params,model:Option<&std::path::Path>,person:&mut Option<Vec<f32>>,working:crate::io::ColorSpace)->Result<Option<ImageF>,String> {
    use std::borrow::Cow;
    let (grade, protected) = grade_and_lock(img, p, model)?;
    let mut out=Cow::Borrowed(img);
    crate::local::apply_in(&mut out,&p.local_layers,model,person,working)?;
    crate::layers::apply_in(&mut out,&p.image_layers,working)?;
    crate::looks::finish(&mut out, grade, protected.as_deref())?;
    Ok(match out {Cow::Owned(image)=>Some(image),Cow::Borrowed(_)=>None})
}

/// Parameters that are neither processed nor approximated and hold a non-zero value:
/// (group, parameter name, value). They need the vendor's models or face landmarks.
pub fn unsupported(params: &Params) -> Vec<(u8, String, String)> {
    params
        .other
        .iter()
        .filter(|(_, v)| v.as_f64().map_or(true, |x| x != 0.0))
        .filter(|(k, _)| !groups::INERT.contains(&k.as_str()))
        // a group this engine processes is never "missing", however it is implemented
        .filter_map(|(k, v)| groups::group_of(k).filter(|g| !groups::PROCESSED.contains(g) || groups::PARTIAL.contains(&k.as_str())).map(|g| (g, k.clone(), v.to_string())))
        .collect()
}

/// Keeps the output of every group so a new parameter set only recomputes what changed.
/// Light, pixel-free features of one source image, small enough to keep a few of them around
/// so switching back to a photo does not have to re-run face detection.
///
/// `None` means "not computed yet", `Some(None)` means "computed, but no face / nothing
/// extractable", `Some(Some(v))` means a feature was found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreviewFeatures {
    pub face_box: Option<Option<[f32; 4]>>,
    pub landmarks: Option<Option<Vec<[f32; 2]>>>,
    pub portrait_mesh: Option<Option<Vec<[f32; 2]>>>,
    pub derived_anchors: Option<Option<Anchors>>,
}

pub struct Engine {
    /// index = group number. Slot 0 holds the source; slot g holds the image that leaves group
    /// g. A group left at its default passes its input on, so its slot shares the Arc of the
    /// slot before, which is also how "did this group change anything" is read back.
    cache: Vec<Option<Arc<ImageF>>>,
    params: Params,
    cube: Option<Arc<CubeLut>>,
    reference_applied: Option<Weak<ImageF>>,
    texture_model_applied: Option<Arc<std::path::PathBuf>>,
    hair_model_applied: Option<Arc<std::path::PathBuf>>,
    facemesh_model_applied: Option<Arc<std::path::PathBuf>>,
    bg_model_applied: Option<Arc<std::path::PathBuf>>,
    /// Reuse segmentation while adjusting the layer stack on an unchanged image.
    local_person: Option<Vec<f32>>,
    working_space: crate::io::ColorSpace,
    scale: f32,
    /// 液化 (group 13) data for this render
    liquify: Liquify,
    /// what the cache was built with, so a change in 液化 restarts from group 13
    liquify_applied: Liquify,
    /// 五官重塑 anchors; None means the face sliders fall back to the 478-point mesh
    anchors: Option<Anchors>,
    anchors_applied: Option<Anchors>,
    /// 网格算出来的锚点（没有人工锚点时用）；`None` = 还没算，`Some(None)` = 算不出
    /// Cached light features of the current source; reset whenever the source changes.
    features: PreviewFeatures,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        Self {
            cache: vec![None; groups::LAST_GROUP as usize + 1],
            params: Params::default(),
            cube: None,
            reference_applied: None,
            texture_model_applied: None,
            hair_model_applied: None,
            facemesh_model_applied: None,
            bg_model_applied: None,
            local_person: None,
            working_space: Default::default(),
            scale: 1.0,
            liquify: Liquify::default(),
            liquify_applied: Liquify::default(),
            anchors: None,
            anchors_applied: None,
            features: PreviewFeatures::default(),
        }
    }

    /// The light features currently cached for this source, for an external LRU to store.
    pub fn export_features(&self) -> PreviewFeatures {
        self.features.clone()
    }

    /// Restores previously exported features for this source, so switching back to a photo
    /// does not re-run face detection. Never changes any pixel result.
    pub fn import_features(&mut self, features: PreviewFeatures) {
        self.features = features;
    }

    /// The 液化 data; a change makes the next render start at group 13.
    pub fn set_liquify(&mut self, liquify: Liquify) {
        self.liquify = liquify;
    }

    /// The 五官重塑 anchors; None means the group falls back to the 478-point mesh.
    pub fn set_anchors(&mut self, anchors: Option<Anchors>) {
        self.anchors = anchors;
    }

    /// The 液化 of the last render.
    pub fn liquify(&self) -> &Liquify {
        &self.liquify_applied
    }

    /// A new source image; every group is recomputed on the next render.
    pub fn set_source(&mut self, img: ImageF) {
        self.set_source_arc(Arc::new(img));
    }

    /// A new shared source image without cloning its pixel buffer; every group is recomputed on
    /// the next render.
    pub fn set_source_arc(&mut self, img: Arc<ImageF>) {
        self.cache = vec![None; groups::LAST_GROUP as usize + 1];
        self.cache[0] = Some(img);
        self.reset_applied_state();
        self.features = PreviewFeatures::default();
    }

    /// The newest cached image at or before `group`.
    fn latest(&self, group: u8) -> Option<Arc<ImageF>> {
        self.cache.get(..=group as usize)?.iter().rev().find_map(|slot| slot.clone())
    }

    /// The image that leaves group `group` (group 0 is the source). A group that was never
    /// computed, because every render so far started after it, hands on the image before it.
    pub fn cached(&self, group: u8) -> Option<Arc<ImageF>> {
        self.latest(group)
    }

    /// Whether group `group` passes its input on at the parameters of the last render; None
    /// when that group has not been computed yet.
    pub fn is_passthrough(&self, group: u8) -> Option<bool> {
        if group == 0 {
            return None;
        }
        let own = self.cache.get(group as usize)?.as_ref()?;
        Some(Arc::ptr_eq(own, &self.latest(group - 1)?))
    }

    /// The parameters of the last render.
    pub fn params(&self) -> &Params {
        &self.params
    }

    /// Parameters this engine cannot process that hold a non-zero value.
    pub fn unsupported(&self) -> Vec<(u8, String, String)> {
        unsupported(&self.params)
    }

    /// Renders the source with `params`. Recomputation starts at the smallest group whose
    /// parameters differ from the previous render.
    ///
    /// `scale` is the resolution of the source relative to the one the pixel sized sliders
    /// (细节, 效果) were set at: 1.0 when they were set on this very size.
    pub fn render(&mut self, params: &Params, assets: &Assets, scale: f32) -> Result<Arc<ImageF>, String> {
        self.render_cancellable(params, assets, scale, || false)?
            .ok_or_else(|| "渲染被取消".to_string())
    }

    /// Renders the source like [Engine::render], checking `is_cancelled` between pipeline groups.
    /// Returns `Ok(None)` if cancelled mid-flight and resets stage cache cleanly (keeping source).
    pub fn render_cancellable<F>(
        &mut self,
        params: &Params,
        assets: &Assets,
        scale: f32,
        mut is_cancelled: F,
    ) -> Result<Option<Arc<ImageF>>, String>
    where
        F: FnMut() -> bool,
    {
        let source = self.cache[0].clone().ok_or("没有载入图片")?;
        if is_cancelled() {
            return Ok(None);
        }
        let path_same = |a: &Option<Arc<std::path::PathBuf>>, b: &Option<Arc<std::path::PathBuf>>| match (a, b) {
            (None, None) => true,
            (Some(x), Some(y)) => Arc::ptr_eq(x, y) || x.as_path() == y.as_path(),
            _ => false,
        };
        let facemesh_same = path_same(&self.facemesh_model_applied, &assets.facemesh_model);
        if !facemesh_same {
            self.features.landmarks = None;
            self.features.derived_anchors = None;
        }
        // 人工锚点优先；没有就用 478 点网格现算的（算一次就缓存，换图或换网格模型时清）
        let anchors = match self.anchors {
            Some(a) => Some(a),
            None if reshape::is_identity(params) => None,
            None => match self.features.derived_anchors.clone() {
                Some(v) => v,
                None => {
                    let v = derive_anchors_cached(&source, assets.facemesh_model.as_deref().map(|p| p.as_path()), &mut self.features);
                    self.features.derived_anchors = Some(v);
                    v
                }
            },
        };
        let mut start = params.changed_processed_group(&self.params).unwrap_or(groups::LAST_GROUP + 1);
        if self.working_space!=assets.working_space {start=start.min(3);}
        let cube_same = match (&self.cube, &assets.cube) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        if !cube_same {
            start = start.min(14);
        }
        let g3_active = !color_match::Match {
            strength: num(params, &["color_match_strength"]),
            tone: crate::spec::current(params,"color_match_tone"),
            color: crate::spec::current(params,"color_match_color"),
            regions: crate::spec::current(params,"color_match_use_regions") > 0.0,
        }
        .is_identity();
        let live_meter = params.light_match_strength > 0. && params.light_profile.is_none();
        let reference = if (g3_active && params.color_profile.is_none()) || live_meter { assets.reference.as_ref().map(Arc::downgrade) } else { None };
        let reference_same = match (&self.reference_applied, &reference) {
            (None, None) => true,
            (Some(a), Some(b)) => Weak::ptr_eq(a, b),
            _ => false,
        };
        if !reference_same {
            start = start.min(if g3_active { 3 } else { 20 });
        }
        if !path_same(&self.hair_model_applied, &assets.hair_model) || !facemesh_same {
            start = start.min(1);
        }
        if !path_same(&self.texture_model_applied, &assets.texture_model) {
            start = start.min(2);
        }
        if !path_same(&self.bg_model_applied, &assets.bg_model) {
            start = start.min(4);
        }
        if self.scale != scale {
            start = start.min(19);
        }
        if self.liquify != self.liquify_applied {
            start = start.min(13);
        }
        if anchors != self.anchors_applied {
            // Groups 1, 5, 6, 7, 8 can all fall back to `face_box(self.anchors)` when YuNet is absent.
            start = start.min(1);
            if matches!(self.features.face_box, Some(None)) {
                self.features.landmarks = None;
            }
        }
        if start < 5 {
            self.features.portrait_mesh = None;
        }
        if start < groups::LOCAL_ADJUSTMENTS {
            self.local_person = None;
        }
        for &group in groups::PROCESSED {
            if group < start {
                continue;
            }
            if is_cancelled() {
                self.reset_stage_cache_keep_source();
                return Ok(None);
            }
            let input = self.latest(group - 1).ok_or(format!("分组 {group} 的输入不在缓存里"))?;
            let out = if group == groups::LOCAL_ADJUSTMENTS {
                match composite(&input, params, assets.bg_model.as_deref().map(|p| p.as_path()), &mut self.local_person, assets.working_space) {
                    Ok(out) => out,
                    Err(e) => {
                        self.reset_stage_cache_keep_source();
                        return Err(e);
                    }
                }
            } else if group == 13 {
                match liquify::try_apply(&input, &self.liquify) {
                    Ok(out) => out,
                    Err(e) => {
                        self.reset_stage_cache_keep_source();
                        return Err(e);
                    }
                }
            } else if group == 9 {
                reshape_group(&input, params, anchors.as_ref())
            } else {
                match apply_group_cached(
                    group, &input, params, assets.cube.as_deref(), scale,
                    assets.texture_model.as_deref().map(|p| p.as_path()),
                    assets.hair_model.as_deref().map(|p| p.as_path()),
                    self.anchors.as_ref(),
                    assets.facemesh_model.as_deref().map(|p| p.as_path()),
                    assets.bg_model.as_deref().map(|p| p.as_path()),
                    assets.reference.as_deref(),
                    assets.working_space,
                    Some(&mut self.features),
                ) {
                    Ok(v) => v,
                    Err(e) => {
                        self.reset_stage_cache_keep_source();
                        return Err(e);
                    }
                }
            };
            self.cache[group as usize] = Some(out.map(Arc::new).unwrap_or(input));
        }
        self.params = params.clone();
        self.working_space=assets.working_space;
        self.cube = assets.cube.clone();
        self.reference_applied = reference;
        self.texture_model_applied = assets.texture_model.clone();
        self.hair_model_applied = assets.hair_model.clone();
        self.facemesh_model_applied = assets.facemesh_model.clone();
        self.bg_model_applied = assets.bg_model.clone();
        self.scale = scale;
        self.liquify_applied = self.liquify.clone();
        self.anchors_applied = anchors;
        Ok(Some(self.latest(groups::LAST_GROUP).unwrap_or(source)))
    }

    fn reset_applied_state(&mut self) {
        self.params = Params::default();
        self.cube = None;
        self.reference_applied = None;
        self.texture_model_applied = None;
        self.hair_model_applied = None;
        self.facemesh_model_applied = None;
        self.bg_model_applied = None;
        self.local_person = None;
        self.scale = 1.0;
        self.liquify_applied = Liquify::default();
        self.anchors_applied = None;
    }

    fn reset_stage_cache_keep_source(&mut self) {
        let src = self.cache.first().cloned().flatten();
        self.cache = vec![None; groups::LAST_GROUP as usize + 1];
        self.cache[0] = src;
        self.reset_applied_state();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: usize, h: usize) -> ImageF {
        let mut img = ImageF::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.set(y * w + x, [x as f32 / w as f32, y as f32 / h as f32, 0.5]);
            }
        }
        img
    }

    #[test]
    fn default_parameters_return_the_source_unchanged() {
        let img = gradient(32, 24);
        let out = process(&img, &Params::default(), &Assets::default(), 1.0, &Liquify::default(), None).unwrap();
        assert_eq!(out.data, img.data);
        let mut e = Engine::new();
        assert!(e.render(&Params::default(), &Assets::default(), 1.0).is_err(), "no source yet");
    }

    #[test]
    fn export_reuses_owned_pixels_for_detail_and_matches_preview_bits() {
        let img = gradient(131, 97);
        let params = Params {
            exposure_c: 15.0,
            detail_noise_luminance: 40.0,
            detail_noise_contrast: 20.0,
            detail_noise_color: 35.0,
            detail_sharp_amount: 80.0,
            effects_grain_amount: 10.0, effects_grain_roughness: 83.0,
            ..Default::default()
        };
        let assets = Assets::default();
        let mut engine = Engine::new();
        engine.set_source(img.clone());
        let preview = engine.render(&params, &assets, 1.0).unwrap();
        let ptr = img.data.as_ptr();
        let out = process_cow(std::borrow::Cow::Owned(img), &params, &assets, 1.0,
                              &Liquify::default(), None, true).unwrap();
        assert_eq!(ptr, out.data.as_ptr());
        assert!(preview.data.iter().map(|v| v.to_bits()).eq(out.data.iter().map(|v| v.to_bits())));
    }

    #[test]
    fn a_change_recomputes_from_its_group_only_and_matches_a_full_run() {
        let mut e = Engine::new();
        e.set_source(gradient(48, 32));
        let first = Params { exposure_c: 0.5, contrast_c: 20.0, ..Default::default() };
        e.render(&first, &Assets::default(), 1.0).unwrap();
        let base15 = e.cached(15).unwrap();
        assert_eq!(e.is_passthrough(14), None, "never computed: the first render started at 15");
        assert!(Arc::ptr_eq(&e.cached(14).unwrap(), &e.cached(0).unwrap()), "so group 14 hands the source on");
        assert_eq!(e.is_passthrough(15), Some(false));
        assert!(e.is_passthrough(16).unwrap() && e.is_passthrough(18).unwrap() && e.is_passthrough(20).unwrap());

        let later = Params { cg_midtones_h: 200.0, cg_midtones_s: 40.0, effects_grain_amount: 30.0, ..first.clone() };
        let out = e.render(&later, &Assets::default(), 1.0).unwrap();
        assert!(Arc::ptr_eq(&base15, &e.cached(15).unwrap()), "group 15 must be reused");
        assert!(e.is_passthrough(16).unwrap() && e.is_passthrough(17).unwrap(), "groups 16 and 17 are reused");
        assert!(!e.is_passthrough(18).unwrap() && e.is_passthrough(19).unwrap() && !e.is_passthrough(20).unwrap());
        assert_eq!(e.is_passthrough(0), None);
        let full = process(&gradient(48, 32), &later, &Assets::default(), 1.0, &Liquify::default(), None).unwrap();
        assert_eq!(out.data, full.data);
    }

    #[test]
    fn an_earlier_change_recomputes_every_later_group() {
        let mut e = Engine::new();
        e.set_source(gradient(32, 24));
        let a = Params { exposure_c: 0.5, cg_global_s: 30.0, ..Default::default() };
        e.render(&a, &Assets::default(), 1.0).unwrap();
        let (old15, old18) = (e.cached(15).unwrap(), e.cached(18).unwrap());
        let b = Params { exposure_c: 0.2, ..a.clone() };
        e.render(&b, &Assets::default(), 1.0).unwrap();
        assert!(!Arc::ptr_eq(&old15, &e.cached(15).unwrap()));
        assert!(!Arc::ptr_eq(&old18, &e.cached(18).unwrap()));
    }

    #[test]
    fn a_new_colour_table_restarts_at_the_filter_group() {
        let cube = Arc::new(CubeLut::parse("TITLE \"flat\"\nLUT_1D_SIZE 2\n0.9 0.2 0.2\n0.9 0.2 0.2\n").unwrap());
        let mut e = Engine::new();
        e.set_source(gradient(16, 16));
        let p = Params { cube_intensity: 80.0, ..Default::default() };
        e.render(&p, &Assets::default(), 1.0).unwrap();
        assert_eq!(e.is_passthrough(14), Some(true), "no colour table selected");
        assert_eq!(e.is_passthrough(15), Some(true));
        let p = Params { cube_intensity: 100.0, ..p };
        let out = e.render(&p, &Assets { cube: Some(cube), texture_model: None, hair_model: None, facemesh_model: None, bg_model: None, reference: None, working_space:Default::default() }, 1.0).unwrap();
        assert_eq!(e.is_passthrough(14), Some(false));
        assert!(Arc::ptr_eq(&out, &e.render(&p, &Assets { cube: e.cube.clone(), texture_model: None, hair_model: None, facemesh_model: None, bg_model: None, reference: None, working_space:Default::default() }, 1.0).unwrap()), "same table and parameters: cached");
        assert!(
            out.data.iter().enumerate().all(|(i, v)| if i % 3 == 0 { (0.899..=0.901).contains(v) } else { (0.199..=0.201).contains(v) }),
            "the table must have been applied"
        );
    }

    #[test]
    fn a_scale_change_reruns_detail_and_effects() {
        let mut e = Engine::new();
        e.set_source(gradient(16, 16));
        let p = Params { effects_grain_amount: 40.0, ..Default::default() };
        e.render(&p, &Assets::default(), 1.0).unwrap();
        let g20 = e.cached(20).unwrap();
        e.render(&p, &Assets::default(), 2.0).unwrap();
        assert!(!Arc::ptr_eq(&g20, &e.cached(20).unwrap()));
    }

    #[test]
    fn a_retouching_change_starts_at_its_own_group() {
        let mut e = Engine::new();
        e.set_source(gradient(16, 16));
        let mut clean = Params { exposure_c: 1.0, ..Default::default() };
        clean.other.insert("whilening_skin_value".into(), serde_json::Value::from(20));
        e.render(&clean, &Assets::default(), 1.0).unwrap();
        assert_eq!(e.is_passthrough(1), None, "the first render started at group 2, so group 1 was never run");
        assert!(Arc::ptr_eq(&e.cached(1).unwrap(), &e.cached(0).unwrap()), "and hands the source on");
        assert_eq!(e.is_passthrough(2), Some(false), "whitening runs in group 2");
        let g2 = e.cached(2).unwrap();
        let mut spotted = clean.clone();
        spotted.other.insert("Remove_freckles_and_acne".into(), serde_json::Value::from(60));
        e.render(&spotted, &Assets::default(), 1.0).unwrap();
        assert_eq!(e.is_passthrough(1), Some(false), "spots are removed in group 1");
        assert!(!Arc::ptr_eq(&g2, &e.cached(2).unwrap()), "group 2 runs again on the cleaned skin");
        assert!(e.unsupported().is_empty(), "blemish and skin sliders are approximated, not missing");
    }

    #[test]
    fn every_group_with_parameters_is_processed() {
        // 1–9、13–21 组现在都有实现；只有 10–12 组没有参数。
        // 这个测试锁住「不会再有组被静默忽略」。
        let mut p = Params::default();
        for (name, value) in [
            ("color_match_strength", 50.0),
            ("idphoto_bg_color", 3.0),
            ("whitening_eyes", 60.0),
            ("lipstick_choice", 50.0),
            ("hair_color_choice", 50.0),
            ("leg_thin", 60.0),
            ("thin_face_left", 30.0),
        ] {
            p.other.insert(name.into(), serde_json::Value::from(value));
        }
        let report = unsupported(&p);
        assert!(report.is_empty(), "所有带参数的分组都应有实现，却报了：{report:?}");
        // 版本开关这类无观感参数不算缺失
        let mut q = Params::default();
        q.other.insert("lique_version".into(), serde_json::Value::from(2));
        assert!(unsupported(&q).is_empty());
    }

    #[test]
    fn engine_features_export_import_and_reset_on_source_switch() {
        let img = gradient(240, 180);
        let mut cold = Engine::new();
        cold.set_source_arc(Arc::new(img.clone()));
        let params = Params::default();
        let assets = Assets::default();
        let first = cold.render(&params, &assets, 1.0).expect("cold render");
        let exported = cold.export_features();

        // A fresh engine that imports the features must produce exactly the same pixels.
        let mut warm = Engine::new();
        warm.set_source_arc(Arc::new(img.clone()));
        warm.import_features(exported.clone());
        let second = warm.render(&params, &assets, 1.0).expect("warm render");
        assert_eq!(
            first.data, second.data,
            "importing features must not change a single pixel"
        );

        // Switching the source must drop the cached features so nothing leaks across photos.
        warm.set_source_arc(Arc::new(gradient(200, 200)));
        assert_eq!(
            warm.export_features(),
            PreviewFeatures::default(),
            "a new source must start with empty features"
        );

        // An imported empty feature set is also fine and must not panic.
        let mut third = Engine::new();
        third.set_source_arc(Arc::new(img));
        third.import_features(PreviewFeatures::default());
        let _ = third.render(&params, &assets, 1.0).expect("render after empty import");
    }

    #[test]
    fn set_source_arc_shares_source_without_copy_and_matches_set_source() {
        let src = Arc::new(gradient(16, 16));
        let mut e_arc = Engine::new();
        e_arc.set_source_arc(Arc::clone(&src));
        let out_passthrough = e_arc.render(&Params::default(), &Assets::default(), 1.0).unwrap();
        assert!(Arc::ptr_eq(&src, &out_passthrough), "passthrough should reuse shared source Arc");

        let mut p = Params::default();
        p.exposure_c = 25.0;
        let out_arc = e_arc.render(&p, &Assets::default(), 1.0).unwrap();

        let mut e_owned = Engine::new();
        e_owned.set_source((*src).clone());
        let out_owned = e_owned.render(&p, &Assets::default(), 1.0).unwrap();
        assert_eq!(out_arc.data, out_owned.data);

        // Switching source (e.g., crop/photo switch) must still apply identical non-default params.
        let src2 = Arc::new(gradient(8, 8));
        e_arc.set_source_arc(Arc::clone(&src2));
        let out_after_switch = e_arc.render(&p, &Assets::default(), 1.0).unwrap();
        assert!(!Arc::ptr_eq(&src2, &out_after_switch), "non-default params must run on new source");
        let full2 = process(&src2, &p, &Assets::default(), 1.0, &Liquify::default(), None).unwrap();
        assert_eq!(out_after_switch.data, full2.data);
    }
}
