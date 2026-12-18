//! 皮肤调整 (group 2), approximated with classical filters.
//!
//! The original runs this group inside its native module, which is not readable. Ported here
//! is the slider set of docs/02 with a colour based skin mask, frequency separation and Oklab
//! colour shifts. Full frames use separate face and body planes when the models
//! are installed. A preselected face ROI already has its own geometric mask.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    color::{rgb_to_oklab, smoothstep},
    filters,
    image::{clamp01, gaussian, gaussian_rows, halve_plane, upscale_plane, ImageF},
    params::Params,
};

/// How much of a pixel is skin, 0..1, from its colour alone: a soft box in YCbCr (BT.601),
/// a saturation floor and a brightness floor that keeps hair and shadows out.
pub fn skin_weight(c: [f32; 3]) -> f32 {
    let (r, g, b) = (c[0] * 255.0, c[1] * 255.0, c[2] * 255.0);
    let top = r.max(g.max(b));
    let saturation = if top > 1e-3 { (top - r.min(g.min(b))) / top } else { 0.0 };
    let cb = 128.0 - 0.168736 * r - 0.331264 * g + 0.5 * b;
    let cr = 128.0 + 0.5 * r - 0.418688 * g - 0.081312 * b;
    smoothstep(0.07, 0.19, saturation)
        * smoothstep(52.0, 70.0, cb)
        * (1.0 - smoothstep(126.0, 146.0, cb))
        * smoothstep(126.0, 138.0, cr)
        * (1.0 - smoothstep(180.0, 198.0, cr))
        * smoothstep(0.13, 0.27, top / 255.0)
}

/// The skin mask of an image, feathered by 1.5 × unit pixels.
pub fn skin_mask(img: &ImageF, unit: f32) -> Vec<f32> {
    let (w, h) = (img.w, img.h);
    let mut raw = vec![0.0f32; w * h];
    raw.par_chunks_mut(w).zip(img.par_rows()).for_each(|(d, row)| {
        for (o, p) in d.iter_mut().zip(row.chunks_exact(3)) {
            *o = skin_weight([p[0], p[1], p[2]]);
        }
    });
    blur_plane(&raw, w, h, 1.5 * unit)
}

pub fn luma(c: [f32; 3]) -> f32 {
    c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722
}

fn luma_plane(img: &ImageF) -> Vec<f32> {
    let mut out = vec![0.0f32; img.w * img.h];
    out.par_chunks_mut(img.w).zip(img.par_rows()).for_each(|(d, row)| {
        for (o, p) in d.iter_mut().zip(row.chunks_exact(3)) {
            *o = luma([p[0], p[1], p[2]]);
        }
    });
    out
}

pub fn blur_plane(plane: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    // At high batch concurrency the three-channel backend has better
    // measured throughput. Keep that path for larger worker pools.
    if sigma > 6.0 && !use_mono_pyramid(sigma, rayon::current_num_threads()) {
        return blur_plane_rgb(plane, w, h, sigma);
    }
    blur_plane_mono(plane, w, h, sigma)
}

fn use_mono_pyramid(sigma: f32, workers: usize) -> bool {
    sigma > 6.0 && sigma.is_finite() && workers <= 4
}

pub(crate) fn blur_plane_mono(plane: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if w == 0 || h == 0 || plane.len() != w * h || !sigma.is_finite() {
        return blur_plane_rgb(plane, w, h, sigma);
    }
    if sigma <= 0.02 {
        return plane.to_vec();
    }
    if sigma > 6.0 {
        let (sw, sh) = ((w + 1) / 2, (h + 1) / 2);
        let small = halve_plane(plane, w, h);
        let filtered = blur_plane_mono(&small, sw, sh, sigma * 0.5);
        return upscale_plane(&filtered, sw, sh, w, h);
    }
    // Match image::gaussian's non-pyramid path, including the accumulation order.
    let r = (sigma * 3.0).ceil() as usize;
    let denom = 2.0 * sigma * sigma;
    let ker: Vec<f32> = (0..=r).map(|i| (-((i * i) as f32) / denom).exp()).collect();
    let sum = ker[0] + 2.0 * ker[1..].iter().sum::<f32>();
    let ker: Vec<f32> = ker.iter().map(|v| v / sum).collect();
    let mut tmp = vec![0.0f32; plane.len()];
    tmp.par_chunks_mut(w).zip(plane.par_chunks(w)).for_each(|(d, s)| {
        for (o, &v) in d.iter_mut().zip(s) {
            *o = ker[0] * v;
        }
        for (k, &wt) in ker.iter().enumerate().skip(1) {
            if 2 * k < w {
                for x in 0..k {
                    d[x] += wt * (s[0] + s[x + k]);
                }
                for ((o, &left), &right) in d[k..w-k].iter_mut().zip(&s[..w-2*k]).zip(&s[2*k..]) {
                    *o += wt * (left + right);
                }
                for x in w-k..w {
                    d[x] += wt * (s[x - k] + s[w - 1]);
                }
            } else {
                for (x, o) in d.iter_mut().enumerate() {
                    *o += wt * (s[x.saturating_sub(k)] + s[(x + k).min(w - 1)]);
                }
            }
        }
    });
    let mut out = vec![0.0f32; plane.len()];
    out.par_chunks_mut(w).enumerate().for_each(|(y, d)| {
        let mut add_row = |sy, wt| {
            let row: &[f32] = &tmp[sy * w..(sy + 1) * w];
            for (acc, &v) in d.iter_mut().zip(row) {
                *acc += wt * v;
            }
        };
        add_row(y, ker[0]);
        for (k, &wt) in ker.iter().enumerate().skip(1) {
            add_row(y.saturating_sub(k), wt);
            add_row((y + k).min(h - 1), wt);
        }
    });
    out
}

fn blur_plane_rgb(plane: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let mut data = vec![0.0f32; w * h * 3];
    for (i, v) in plane.iter().enumerate() {
        data[i * 3] = *v;
    }
    gaussian(&ImageF::from_vec(w, h, data), sigma).data.into_iter().step_by(3).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Skin {
    /// 高低频磨皮（脸部）and（身体）, 0..100 = 0: the switches of the two strengths below
    pub high_low_face: f32,
    pub high_low_body: f32,
    /// 高频强度 −100..100 = 5 and 低频强度 0..100 = 65, each for face and body
    pub high_frequency_face: f32,
    pub low_frequency_face: f32,
    pub high_frequency_body: f32,
    pub low_frequency_body: f32,
    /// 水润磨皮（脸部 / 身体）: edge preserving smoothing, 0..100 = 0
    pub guided_face: f32,
    pub guided_body: f32,
    /// 表面磨皮（脸部）0..100 = 0
    pub surface: f32,
    /// 质感磨皮 0..100 = 0
    pub texture_smooth: f32,
    /// 中性灰平整 and 中性灰立体, 0..100 = 0
    pub neutral_flat: f32,
    pub neutral_volume: f32,
    /// 皮肤质感: 光泽度 −100..100 = 0, 皮肤细节 0..100 = 0
    pub gloss: f32,
    pub detail: f32,
    /// 皮肤颜色: 肤色透亮、肤色美白、皮肤红润, 0..100 = 0
    pub brighten: f32,
    pub whiten: f32,
    pub rosy: f32,
    /// 肤色统一（脸部 / 身体）0..100 = 0, with 影调 = 25, 颜色 = 100, 匹配脸部 = 70
    pub unify_face: f32,
    pub unify_body: f32,
    pub unify_tone: f32,
    pub unify_color: f32,
    pub unify_match_face: f32,
    /// 肤色色温 and 肤色色调, −100..100 = 0
    pub temp: f32,
    pub tint: f32,
}

impl Default for Skin {
    fn default() -> Self {
        Self {
            high_low_face: 0.0,
            high_low_body: 0.0,
            high_frequency_face: 5.0,
            low_frequency_face: 65.0,
            high_frequency_body: 5.0,
            low_frequency_body: 65.0,
            guided_face: 0.0,
            guided_body: 0.0,
            surface: 0.0,
            texture_smooth: 0.0,
            neutral_flat: 0.0,
            neutral_volume: 0.0,
            gloss: 0.0,
            detail: 0.0,
            brighten: 0.0,
            whiten: 0.0,
            rosy: 0.0,
            unify_face: 0.0,
            unify_body: 0.0,
            unify_tone: 25.0,
            unify_color: 100.0,
            unify_match_face: 70.0,
            temp: 0.0,
            tint: 0.0,
        }
    }
}

/// (parameter name, label, slider field, starts an effect): the sliders of 皮肤调整 in the
/// order of the original. Slider ranges: 0..100, except 高频强度 −100..100 and 肤色色温 / 色调.
pub const SLIDERS: &[(&str, &str, fn(&mut Skin) -> &mut f32, bool)] = &[
    ("neutral_gray_skin_value", "中性灰平整", |s| &mut s.neutral_flat, true),
    ("mid_gray_volume", "中性灰立体", |s| &mut s.neutral_volume, true),
    ("texture_smooth_value", "质感磨皮", |s| &mut s.texture_smooth, true),
    ("High_low_sliderA_value", "高低频磨皮（脸部）", |s| &mut s.high_low_face, true),
    ("High_frequency_abrasion", "高频强度", |s| &mut s.high_frequency_face, false),
    ("Low_frequency_abrasion", "低频强度", |s| &mut s.low_frequency_face, false),
    ("High_low_sliderA_body_value", "高低频磨皮（身体）", |s| &mut s.high_low_body, true),
    ("High_frequency_abrasion_body", "高频强度（身体）", |s| &mut s.high_frequency_body, false),
    ("Low_frequency_abrasion_body", "低频强度（身体）", |s| &mut s.low_frequency_body, false),
    ("guided_filter_v", "水润磨皮（脸部）", |s| &mut s.guided_face, true),
    ("guided_filter_body_v", "水润磨皮（身体）", |s| &mut s.guided_body, true),
    ("moisturizing_grinding", "表面磨皮（脸部）", |s| &mut s.surface, true),
    ("gloss_skin_value", "光泽度", |s| &mut s.gloss, true),
    ("skin_details_v", "皮肤细节", |s| &mut s.detail, true),
    ("brightening_skin_tone_value", "肤色透亮", |s| &mut s.brighten, true),
    ("whilening_skin_value", "肤色美白", |s| &mut s.whiten, true),
    ("rosy_skin_value", "皮肤红润", |s| &mut s.rosy, true),
    ("skin_unify_face", "肤色统一（脸部）", |s| &mut s.unify_face, true),
    ("skin_unify_body", "肤色统一（身体）", |s| &mut s.unify_body, true),
    ("skin_unify_body_light", "肤色统一 · 影调", |s| &mut s.unify_tone, false),
    ("skin_unify_body_color_a", "肤色统一 · 颜色", |s| &mut s.unify_color, false),
    ("skin_unify_body_color_b", "肤色统一 · 匹配脸部", |s| &mut s.unify_match_face, false),
    ("sewen_value_skin", "肤色色温", |s| &mut s.temp, true),
    ("sediao_value_skin", "肤色色调", |s| &mut s.tint, true),
];

impl Skin {
    /// Reads the parameters of group 2 out of the wire format; anything missing is at its default.
    pub fn from_params(params: &Params) -> Skin {
        let mut skin = Skin::default();
        for (name, _, field, _) in SLIDERS {
            if let Some(value) = params.other.get(*name).and_then(Value::as_f64) {
                *field(&mut skin) = value as f32;
            }
        }
        skin
    }

    /// True when every slider that starts an effect is at zero.
    pub fn is_identity(&self) -> bool {
        self.high_low_face == 0.0
            && self.high_low_body == 0.0
            && self.guided_face == 0.0
            && self.guided_body == 0.0
            && self.surface == 0.0
            && self.texture_smooth == 0.0
            && self.neutral_flat == 0.0
            && self.neutral_volume == 0.0
            && self.gloss == 0.0
            && self.detail == 0.0
            && self.brighten == 0.0
            && self.whiten == 0.0
            && self.rosy == 0.0
            && self.unify_face == 0.0
            && self.unify_body == 0.0
            && self.temp == 0.0
            && self.tint == 0.0
    }
}

/// Mean chroma and lightness of the skin, weighted by the mask: (a, b, L, weight) in Oklab.
fn skin_mean_serial(img: &ImageF, mask: &[f32]) -> [f32; 4] {
    let mut acc = [0.0f32; 4];
    for (i, m) in mask.iter().enumerate() {
        if *m < 0.05 {
            continue;
        }
        let lab = rgb_to_oklab(img.get(i));
        acc[0] += lab[1] * m;
        acc[1] += lab[2] * m;
        acc[2] += lab[0] * m;
        acc[3] += m;
    }
    if acc[3] > 1e-6 {
        [acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3], acc[3]]
    } else {
        [0.0; 4]
    }
}

fn skin_mean(img: &ImageF, mask: &[f32]) -> [f32; 4] {
    const BLOCK: usize = 128 * 1024;
    if mask.len() < BLOCK * 2 || rayon::current_num_threads() < 2 {
        return skin_mean_serial(img, mask);
    }
    let mut products = vec![[0.0f32; 3]; BLOCK];
    let mut acc = [0.0f32; 4];
    for (b, weights) in mask.chunks(BLOCK).enumerate() {
        let scratch = &mut products[..weights.len()];
        let offset = b * BLOCK;
        scratch.par_iter_mut().zip(weights.par_iter()).enumerate().for_each(|(k, (p, m))| {
            if *m < 0.05 { return; }
            let lab = rgb_to_oklab(img.get(offset + k));
            *p = [lab[1] * m, lab[2] * m, lab[0] * m];
        });
        // Only the independent conversion is concurrent; retain the original
        // row-major f32 addition order, without adding placeholders for skipped pixels.
        for (p, m) in scratch.iter().zip(weights) {
            if *m < 0.05 { continue; }
            acc[0] += p[0];
            acc[1] += p[1];
            acc[2] += p[2];
            acc[3] += m;
        }
    }
    if acc[3] > 1e-6 {
        [acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3], acc[3]]
    } else {
        [0.0; 4]
    }
}

/// 皮肤调整 on img; None when every slider is at zero. Lengths scale with the image: they
/// are set for the default working size (longest edge 3000 pixels).
pub fn apply(img: &ImageF, s: &Skin) -> Option<ImageF> {
    apply_with_residual(img, s, None)
}

/// 同上，但质感磨皮改用模型残差（zrdn_zg）。
///
/// 原版的做法是 `c += 残差 × (滑块 × 2 / 100)`，并在按 mask 混回；
/// 传 Some 后就不再叠加经典实现里的 blur 近似，避免重复计算。
pub fn apply_with_residual(img: &ImageF, s: &Skin, residual: Option<&[f32]>) -> Option<ImageF> {
    if s.is_identity() {
        return None;
    }
    Some(apply_cow(std::borrow::Cow::Borrowed(img), s, residual, None))
}

#[cfg(test)]
pub(crate) fn apply_owned(img: ImageF, s: &Skin, residual: Option<&[f32]>) -> ImageF {
    if s.is_identity() {
        return img;
    }
    apply_cow(std::borrow::Cow::Owned(img), s, residual, None)
}

type Regions<'a> = &'a (dyn Fn(usize, usize) -> [f32; 2] + Sync);

pub(crate) fn apply_frame(input: std::borrow::Cow<'_, ImageF>, s: &Skin,
                          residual: Option<&[f32]>) -> Result<ImageF, String> {
    if s.is_identity() { return Ok(input.into_owned()); }
    let regional = s.texture_smooth != 0. || s.detail != 0. || s.high_low_face != 0. || s.high_low_body != 0. || s.guided_face != 0.
        || s.guided_body != 0. || s.surface != 0. || s.unify_face != 0. || s.unify_body != 0.;
    if regional && crate::local::segmentation_model().is_some() {
        let regions = crate::local::skin_regions(&input)?;
        return Ok(apply_cow(input, s, residual, Some(&regions)));
    }
    // Model-free builds retain the original colour-based skin mask.
    Ok(apply_cow(input, s, residual, None))
}

/// Independent chroma targets, with a bounded, deterministic sample count on RAWs.
fn region_means(img: &ImageF, mask: &[f32], regions: Option<Regions<'_>>) -> [[f32; 4]; 2] {
    let Some(parts) = regions else { return [skin_mean(img, mask); 2] };
    let stride = img.w.max(img.h).div_ceil(1024).max(1);
    let mut sums = [[0f64; 4]; 2];
    for y in (0..img.h).step_by(stride) {
        for x in (0..img.w).step_by(stride) {
            let i = y * img.w + x;
            if mask[i] < 0.05 { continue; }
            for (sum, weight) in sums.iter_mut().zip(parts(x, y)) {
                let m = weight * mask[i];
                if m < 0.05 { continue; }
                let [l, a, b] = rgb_to_oklab(img.get(i));
                for (dst, v) in sum.iter_mut().zip([a, b, l, 1.]) { *dst += (v * m) as f64; }
            }
        }
    }
    sums.map(|[a, b, l, n]| if n > 0. {
        [(a / n) as f32, (b / n) as f32, (l / n) as f32, n as f32]
    } else { [0.; 4] })
}

fn apply_cow(input: std::borrow::Cow<'_, ImageF>, s: &Skin, residual: Option<&[f32]>,
             regions: Option<Regions<'_>>) -> ImageF {
    let img = input.as_ref();
    let (w, h) = (img.w, img.h);
    let long = w.max(h) as f32;
    let unit = (long / 3000.0).max(0.05);
    // 有模型残差时，质感磨皮不再走 blur 近似
    let texture_smooth = if residual.is_some() { 0.0 } else { s.texture_smooth };

    let high_face = s.high_low_face * s.high_frequency_face / 10_000.;
    let high_body = s.high_low_body * s.high_frequency_body / 10_000.;
    let fine_face = 0.6 * high_face.max(0.) + 0.7 * (s.guided_face + s.surface) / 100.;
    let fine_body = 0.6 * high_body.max(0.) + 0.7 * s.guided_body / 100.;
    let soft_face = s.high_low_face * s.low_frequency_face / 10_000. + 0.3 * s.guided_face / 100.;
    let soft_body = s.high_low_body * s.low_frequency_body / 10_000. + 0.3 * s.guided_body / 100.;
    let need_fine = high_face != 0. || high_body != 0. || fine_face > 0. || fine_body > 0. || texture_smooth > 0.;
    let need_soft = soft_face > 0. || soft_body > 0. || texture_smooth > 0.;
    let keep = 1.0 - 0.7 * clamp01(s.detail / 100.0);
    let unify_face = clamp01(s.unify_face / 100.);
    let unify_body = clamp01(s.unify_body / 100.) * clamp01(s.unify_color / 100.);
    let tone_unify = clamp01(s.unify_body / 100.) * clamp01(s.unify_tone / 100.);

    // Run skin_mask in parallel with all active precomputed filter passes; use deferred gaussian_rows for gloss/detail.
    let (mask, ((smooth, soft_blur), (shading, (tex_soft, tex_micro)))) = rayon::join(
        || skin_mask(img, unit),
        || {
            rayon::join(
                || {
                    rayon::join(
                        || {
                            need_fine.then(|| {
                                let shrink = (1280.0 / long).min(1.0);
                                filters::guided_color_rows(img, ((9.0 * unit * shrink).round() as usize).max(1), 0.02)
                            })
                        },
                        || need_soft.then(|| gaussian_rows(img, 12.0 * unit)),
                    )
                },
                || {
                    rayon::join(
                        || {
                            (s.neutral_flat != 0.0 || s.neutral_volume != 0.0 || tone_unify > 0.0).then(|| {
                                let luma = luma_plane(img);
                                rayon::join(
                                    || blur_plane_mono(&luma, w, h, 9.0 * unit),
                                    || blur_plane_mono(&luma, w, h, 34.0 * unit),
                                )
                            })
                        },
                        || {
                            rayon::join(
                                || (s.gloss != 0.0).then(|| gaussian_rows(img, 5.0 * unit)),
                                || (s.detail != 0.0).then(|| gaussian_rows(img, unit.max(0.55))),
                            )
                        },
                    )
                },
            )
        },
    );
    let colour_on =
        s.brighten != 0.0 || s.whiten != 0.0 || s.rosy != 0.0 || s.temp != 0.0 || s.tint != 0.0;
    let [face_mean, mut body_mean] = if unify_face > 0. || unify_body > 0. {
        region_means(img, &mask, regions)
    } else { [[0.; 4]; 2] };
    if face_mean[3] > 0. {
        for c in 0..2 {
            body_mean[c] += (face_mean[c] - body_mean[c]) * clamp01(s.unify_match_face / 100.);
        }
    }
    // 质感磨皮的残差处理（见下面循环里的注释）：死区随滑杆下降、增益随滑杆上升
    let texture_slider = if s.texture_smooth.is_finite() { (s.texture_smooth / 100.0).clamp(0.0, 1.0) } else { 0.0 };
    let texture_gate = if texture_slider > 0.0 { (1.5 / 255.0) / texture_slider.sqrt() } else { f32::INFINITY };
    let texture_response = texture_slider.powf(0.35);
    let texture_gain = 1.05 * texture_response;
    // Large model residuals can bleach lip contours. Limit just this correction
    // to the calibrated full-slider range (10 levels in tests/texture_model.rs).
    let texture_limit = (10.0 / 255.0) * texture_response;

    let srgb_lut = crate::color::srgb_to_lin_lut();
    let lin_lut = crate::color::lin_to_srgb_sqrt_lut();
    let (mut out, original) = match input {
        std::borrow::Cow::Owned(img) => (img, None),
        std::borrow::Cow::Borrowed(img) => (ImageF::new(w, h), Some(img)),
    };
    out.par_rows_mut().enumerate().for_each_init(
        || (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
        |(smooth_scratch, blur_scratch, soft_scratch, micro_scratch), (y, row)| {
            if let Some(original) = original {
                row.copy_from_slice(original.row(y));
            }
            let mask_row = &mask[y * w..(y + 1) * w];
            if mask_row.iter().all(|&m| m <= 1e-4) {
                return;
            }
            let smooth = smooth.as_ref().map(|f| f.row(y, smooth_scratch));
            let soft_blur = soft_blur.as_ref().map(|f| f.row(y, blur_scratch));
            let t_soft = tex_soft.as_ref().map(|f| f.row(y, soft_scratch));
            let t_micro = tex_micro.as_ref().map(|f| f.row(y, micro_scratch));
            for (x, o) in row.chunks_exact_mut(3).enumerate() {
                let i = y * w + x;
                let m = mask[i];
                if m <= 1e-4 {
                    continue;
                }
                let [face, body] = regions.map_or([1., 1.], |parts| parts(x, y));
                let coverage=clamp01(face+body);
                // Attenuate on steep edges so a nose contour or eyelid never
                // becomes a low-frequency blemish.
                let structure=if let Some(near)=&smooth{
                    let j=x*3;
                    let diff=(o[0]-near[j]).abs().max((o[1]-near[j+1]).abs()).max((o[2]-near[j+2]).abs());
                    1.-smoothstep(0.027,0.10,diff)
                }else{1.};
                let mut c = [o[0], o[1], o[2]];
                if let Some((near, far)) = &shading {
                    let tone = ((-0.55 * s.neutral_flat + 0.45 * s.neutral_volume) / 100.0 - 0.6 * tone_unify * body) * (near[i] - far[i]) * m;
                    c[0] += tone;
                    c[1] += tone;
                    c[2] += tone;
                }
                if let Some(smooth) = &smooth {
                    let sm = &smooth[x * 3..x * 3 + 3];
                    let high_amount = clamp01(fine_face * face + fine_body * body + 0.43 * texture_smooth / 100. * coverage);
                    let k = high_amount * keep * m * structure;
                    c[0] += (sm[0] - c[0]) * k;
                    c[1] += (sm[1] - c[1]) * k;
                    c[2] += (sm[2] - c[2]) * k;
                }
                if let Some(blur) = &soft_blur {
                    let b = &blur[x * 3..x * 3 + 3];
                    let low_amount = clamp01(soft_face * face + soft_body * body + 0.43 * texture_smooth / 100. * coverage);
                    let base_l=0.299*o[0]+0.587*o[1]+0.114*o[2];
                    let low_l=0.299*b[0]+0.587*b[1]+0.114*b[2];
                    let k = low_amount * m * structure*(1.-smoothstep(0.04,0.15,(base_l-low_l).abs()));
                    c[0] += (b[0] - c[0]) * k;
                    c[1] += (b[1] - c[1]) * k;
                    c[2] += (b[2] - c[2]) * k;
                }
                // Negative high-frequency strength restores fine texture after
                // low-frequency smoothing, including fully softened presets.
                let restore = (-high_face).max(0.) * face + (-high_body).max(0.) * body;
                if restore > 0. {
                    if let Some(sm) = smooth {
                        for ch in 0..3 {
                            c[ch] += (o[ch] - sm[x * 3 + ch]).clamp(-0.08, 0.08) * 0.6 * restore * m;
                        }
                    }
                }
                if t_soft.is_some() || t_micro.is_some() {
                    let gloss = 0.6 * s.gloss / 100.0 * m;
                    let detail = 0.5 * s.detail / 100.0 * m * coverage;
                    let base = c;
                    if let Some(sv_row) = &t_soft {
                        let sv = &sv_row[x * 3..x * 3 + 3];
                        c[0] += (base[0] - sv[0]) * gloss;
                        c[1] += (base[1] - sv[1]) * gloss;
                        c[2] += (base[2] - sv[2]) * gloss;
                    }
                    if let Some(mv_row) = &t_micro {
                        let mv = &mv_row[x * 3..x * 3 + 3];
                        c[0] += (base[0] - mv[0]) * detail;
                        c[1] += (base[1] - mv[1]) * detail;
                        c[2] += (base[2] - mv[2]) * detail;
                    }
                }
                if let Some(res) = residual {
                    let a = res[i] * m * coverage * structure;
                    let d = ((a.abs() - texture_gate).max(0.0) * if a < 0.0 { -texture_gain } else { texture_gain })
                        .clamp(-texture_limit, texture_limit);
                    if d != 0.0 {
                        c[0] += d;
                        c[1] += d;
                        c[2] += d;
                    }
                }
                let (unify, mean) = if unify_face * face >= unify_body * body {
                    (unify_face * face, face_mean)
                } else { (unify_body * body, body_mean) };
                if colour_on || (unify > 0. && mean[3] > 0.) {
                    let mut lab = crate::color::rgb_to_oklab_with(srgb_lut, c);
                    lab[0] += (0.130 * s.brighten + 0.0912 * s.whiten) / 100.0 * m;
                    let chroma_gain = 1.0 + (0.060 * s.brighten - 0.300 * s.whiten) / 100.0 * m;
                    lab[1] = lab[1] * chroma_gain + (0.045 * s.rosy + 0.02 * s.temp + 0.04 * s.tint) / 100.0 * m;
                    lab[2] = lab[2] * chroma_gain + (-0.015 * s.rosy + 0.06 * s.temp - 0.02 * s.tint) / 100.0 * m;
                    if unify > 0.0 && mean[3] > 1e-6 {
                        let k = 0.75 * unify * m;
                        lab[1] = mean[0] + (lab[1] - mean[0]) * (1.0 - k);
                        lab[2] = mean[1] + (lab[2] - mean[1]) * (1.0 - k);
                    }
                    c = crate::color::oklab_to_rgb_with(lin_lut, lab);
                }
                o.copy_from_slice(&c.map(clamp01));
            }
        },
    );
    out
}

#[cfg(test)]
#[test]
fn owned_skin_reuses_buffer_and_matches_borrowed_bits() {
    for (w, h) in [(1, 23), (65, 53), (3601, 31)] {
        let img = ImageF::from_vec(w, h, (0..w*h).flat_map(|i| {
            let n = ((i * 311) % 1719) as f32 / 8192.0;
            if i % 71 < 49 { [0.58 + n, 0.31 + n, 0.20 + n] } else { [n; 3] }
        }).collect());
        let model_result: Vec<f32> = (0..w*h).map(|i| ((i % 29) as f32 - 14.0) / 512.0).collect();
        for (s, residual) in [
            (Skin::default(), None),
            (Skin { whiten: 40.0, guided_face: 42.0, ..Skin::default() }, None),
            (Skin { brighten: 25.0, neutral_flat: 43.0, unify_body: 35.0, gloss: -42.0, detail: 46.0, ..Skin::default() }, None),
            (Skin { texture_smooth: 42.0, detail: 23.0, ..Skin::default() }, Some(model_result.as_slice())),
        ] {
            let expected = apply_with_residual(&img, &s, residual).unwrap_or_else(|| img.clone());
            let owned = img.clone();
            let ptr = owned.data.as_ptr();
            let actual = apply_owned(owned, &s, residual);
            assert_eq!(actual.data.as_ptr(), ptr);
            assert!(expected.data.iter().map(|v|v.to_bits()).eq(actual.data.iter().map(|v|v.to_bits())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_and_body_smoothing_are_independent_and_unify_ignores_body_colour_on_face() {
        let mut img = noisy_halves(96, 32);
        for y in 0..img.h {
            for x in 16..32 {
                let i = y * img.w + x;
                let mut c = img.get(i);
                c[1] -= 0.08;
                img.set(i, c);
            }
        }
        let regions = |x: usize, _: usize| if x < 16 { [1., 0.] }
            else if x < 32 { [0., 1.] } else { [0., 0.] };
        let render = |s: Skin| apply_cow(std::borrow::Cow::Borrowed(&img), &s, None, Some(&regions));
        let changed = |out: &ImageF, x: usize| (0..img.h).any(|y| {
            let i = y * img.w + x;
            img.get(i) != out.get(i)
        });
        for s in [
            Skin { guided_face: 85., ..Default::default() },
            Skin { surface: 75., ..Default::default() },
            Skin { unify_face: 90., unify_color: 0., ..Default::default() },
        ] {
            let out = render(s);
            assert!(changed(&out, 7));
            assert!(!changed(&out, 25) && !changed(&out, 39));
            assert_eq!(out.data, render(Skin { unify_color: 100., ..s }).data);
        }
        for s in [
            Skin { guided_body: 85., ..Default::default() },
            Skin { unify_body: 90., unify_color: 0., unify_tone: 90., ..Default::default() },
            Skin { high_low_body: 80., high_frequency_body: -60., ..Default::default() },
        ] {
            let out = render(s);
            assert!(!changed(&out, 7) && !changed(&out, 39));
            assert!(changed(&out, 25));
        }
        let body = Skin { unify_body: 100., unify_tone: 0., unify_match_face: 0., ..Default::default() };
        let matched = Skin { unify_match_face: 100., ..body };
        assert_ne!(render(body).data, render(matched).data);
        assert_eq!(render(matched).data, apply_cow(std::borrow::Cow::Owned(img.clone()), &matched, None, Some(&regions)).data);
    }

    #[test]
    fn negative_high_frequency_restores_texture_even_in_heavy_preset() {
        let img = noisy_halves(64, 32);
        let strong = Skin { high_low_face: 100., high_frequency_face: -50., low_frequency_face: 80.,
            guided_face: 80., surface: 30., ..Default::default() };
        let zero = Skin { high_frequency_face: 0., ..strong };
        let roughness = |out: &ImageF| (1..28).map(|x| (out.get(x)[1] - out.get(x-1)[1]).abs()).sum::<f32>();
        assert!(roughness(&apply(&img, &strong).unwrap()) > roughness(&apply(&img, &zero).unwrap()));
        let disabled = Skin { high_low_face: 0., ..strong };
        assert_eq!(apply(&img, &disabled).unwrap().data,
                   apply(&img, &Skin { high_frequency_face: 0., ..disabled }).unwrap().data);
    }

    #[test]
    fn texture_residual_outliers_are_bounded_for_both_signs() {
        let img = ImageF::from_vec(16, 16, [0.85, 0.65, 0.55].repeat(256));
        let before = img.to_u8();
        for sign in [-1.0f32, 1.0] {
            let residual = vec![sign * 0.35; img.n()];
            let mut previous = 0.0;
            for texture_smooth in [20.0, 60.0, 100.0] {
                let cfg = Skin { texture_smooth, ..Skin::default() };
                let out = apply_with_residual(&img, &cfg, Some(&residual)).unwrap();
                let delta = (out.get(128)[0] - img.get(128)[0]) * sign;
                assert!(delta > previous);
                previous = delta;
                assert!(out.to_u8().iter().zip(&before).all(|(&a, &b)| a.abs_diff(b) <= 10));
            }
        }
    }

    #[test]
    fn parallel_skin_mean_preserves_original_accumulation_bits() {
        let w=723;
        let h=391;
        let n=w*h;
        fn mix(mut x: u32) -> f32 {
            x ^= x >> 16;
            x = x.wrapping_mul(0x7feb352d);
            x ^= x >> 15;
            (x >> 8) as f32 / 16_777_215.0
        }
        let data=(0..n*3).map(|i| mix(i as u32)).collect();
        let img=ImageF::from_vec(w,h,data);
        let weights=(0..n).map(|i| if i%11<4 { 0.0 } else { mix((2_651_774_713_u32).wrapping_mul(i as u32)) }).collect::<Vec<_>>();
        let pool=rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
        let fast=pool.install(|| super::skin_mean(&img,&weights));
        let slow=super::skin_mean_serial(&img,&weights);
        assert_eq!(fast.map(f32::to_bits),slow.map(f32::to_bits));
    }

    #[test]
    fn single_channel_blur_matches_rgb_bit_for_bit() {
        for (w, h) in [(1, 1), (1, 19), (17, 1), (3, 5), (8, 8), (61, 47), (97, 16)] {
            for mask_kind in 0..4 {
                let mut state = 725_948_163u32;
                let data = (0..w*h).map(|i| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    match mask_kind {
                        0 => 0.37,
                        1 => if i % w >= w / 2 { 1.0 } else { 0.0 },
                        2 => if i == w*h/2 { 1.0 } else { 0.0 },
                        _ => ((state >> 8) as f32) / 16_777_215.0,
                    }
                }).collect::<Vec<f32>>();
                for sigma in [0.0, 0.02, 0.05, 0.6, 1.5, 3.0, 6.0, 6.01, 12.0, 24.0, 68.0] {
                    let a = blur_plane_rgb(&data, w, h, sigma);
                    let b = super::blur_plane_mono(&data, w, h, sigma);
                    assert!(a.iter().map(|v| v.to_bits()).eq(b.iter().map(|v| v.to_bits())),
                        "size {w}x{h}, pattern {mask_kind}, sigma {sigma}");
                }
            }
        }
    }

    #[test]
    fn mono_pyramid_keeps_high_concurrency_baseline() {
        for sigma in [6.01, 17.0, 68.0] {
            for threads in [1, 2, 3, 4] {
                assert!(super::use_mono_pyramid(sigma, threads));
            }
            for threads in [5, 8, 9, 32] {
                assert!(!super::use_mono_pyramid(sigma, threads));
            }
        }
        let data = (0..63*35).map(|i| ((i*73)%1021) as f32 / 1021.0).collect::<Vec<_>>();
        for n in [1, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap();
            pool.install(|| {
                let actual = blur_plane(&data, 63, 35, 18.0);
                let expected = blur_plane_rgb(&data, 63, 35, 18.0);
                assert!(actual.iter().map(|x|x.to_bits()).eq(expected.iter().map(|x|x.to_bits())));
            });
        }
    }

    #[test]
    fn skin_colours_score_high_and_greys_do_not() {
        assert!(skin_weight([0.95, 0.79, 0.69]) > 0.9, "light skin");
        assert!(skin_weight([0.78, 0.53, 0.26]) > 0.9, "tan skin");
        assert!(skin_weight([0.43, 0.27, 0.19]) > 0.8, "dark skin");
        assert!(skin_weight([0.6, 0.64, 0.72]) < 0.05, "blue grey background");
        assert!(skin_weight([0.84, 0.85, 0.86]) < 0.05, "light neutral grey");
        assert!(skin_weight([0.1, 0.09, 0.08]) < 0.05, "black hair");
        assert!(skin_weight([1.0, 1.0, 1.0]) < 0.05, "white");
    }

    fn noisy_halves(w: usize, h: usize) -> ImageF {
        let mut img = ImageF::new(w, h);
        let mut state = 7u32;
        for y in 0..h {
            for x in 0..w {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = (state >> 8) as f32 / 8388608.0 - 1.0;
                let base = if x < w / 2 { [0.95, 0.79, 0.69] } else { [0.58, 0.63, 0.72] };
                img.set(y * w + x, [base[0] + n * 0.04, base[1] + n * 0.04, base[2] + n * 0.04]);
            }
        }
        img
    }

    #[test]
    fn smoothing_softens_skin_and_leaves_the_rest_alone() {
        let (w, h) = (64, 32);
        let img = noisy_halves(w, h);
        let s = Skin { high_low_face: 100.0, high_frequency_face: 100.0, low_frequency_face: 65.0, ..Default::default() };
        let out = apply(&img, &s).unwrap();
        let roughness = |i: &ImageF, x0: usize, x1: usize| -> f32 {
            let mut acc = 0.0;
            let mut n = 0.0;
            for y in 0..h {
                for x in x0 + 1..x1 {
                    acc += (i.get(y * w + x - 1)[1] - i.get(y * w + x)[1]).abs();
                    n += 1.0;
                }
            }
            acc / n
        };
        let (before, after) = (roughness(&img, 1, w / 2 - 4), roughness(&out, 1, w / 2 - 4));
        assert!(after < before * 0.6, "skin texture {before} -> {after}");
        for y in 0..h {
            for x in w / 2 + 4..w {
                assert_eq!(out.get(y * w + x), img.get(y * w + x), "the background keeps its texture");
            }
        }
    }

    #[test]
    fn whitening_lifts_skin_only() {
        let (w, h) = (32, 16);
        let mut img = ImageF::new(w, h);
        for i in 0..w * h {
            img.set(i, if i % w < w / 2 { [0.85, 0.66, 0.55] } else { [0.3, 0.35, 0.45] });
        }
        let out = apply(&img, &Skin { whiten: 100.0, ..Default::default() }).unwrap();
        let mean = |img: &ImageF, x0: usize, x1: usize| -> f32 {
            (0..w * h).filter(|&p| p % w >= x0 && p % w < x1).map(|k| img.get(k)[1]).sum::<f32>() / ((x1 - x0) * h) as f32
        };
        assert!(mean(&out, 2, w / 2 - 2) > mean(&img, 2, w / 2 - 2) + 0.03);
        assert!((mean(&out, w / 2 + 2, w - 2) - mean(&img, w / 2 + 2, w - 2)).abs() < 1e-6);
        assert!(apply(&img, &Skin::default()).is_none());
        assert!(Skin::from_params(&Params::default()).is_identity());
        let mut p = Params::default();
        p.other.insert("sewen_value_skin".into(), serde_json::json!(20));
        let read = Skin::from_params(&p);
        assert_eq!((read.temp, read.high_frequency_face, read.low_frequency_face), (20.0, 5.0, 65.0));
    }
}
