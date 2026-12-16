//! 细节 panel: noise reduction and sharpening.
//!
//! The original implements these in its backend C++, which is not readable, so the numbers
//! below were measured on synthetic images fed through `--engine native` (tmp/g19g20):
//!
//! - 锐化 is an unsharp mask with a **fixed small radius**: a 40/255 step gets a 1 px overshoot
//!   of 0.13·A at 数量=80, 细节=25, which is x + k·(x − Gσ x) with σ≈0.65 px and k≈0.67. The
//!   response is linear in the grating amplitude from 4/255 up (no noise gate worth modelling).
//! - 半径 0 and 10 give byte identical output (σ≈0.65 px); 30 → 1.35 px, 100 → ~4 px.
//! - 细节 is really a gain switch: 0 → 1.83×, 25 (default) → 1×, ≥50 → no sharpening at all.
//! - 降噪 is a low-pass that is nearly amplitude independent up to 15/255 (that noise is removed
//!   completely) but keeps a little structure at large contrast: a 120/255 step is only ramped to
//!   ~70 %, so σ(L)=60 ≈ 1.7 px with a range window of ~0.25 (a bilateral, see filters).
//!
//! Processing order is noise reduction first, then sharpening.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    color::smoothstep,
    filters,
    image::{clamp01, gaussian_rows, ImageF},
};

/// 锐化. On the interface: 数量 0..150 = 0, 半径 5..30 = 10, 细节 0..100 = 25, 蒙版 0..100 = 0.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sharpen {
    pub amount: f32,
    /// interface units; 0..10 all mean a ~0.65 px blur, 30 ≈ 1.35 px
    pub radius: f32,
    /// 细节: 0 sharpens 1.8× more, 25 (default) is the reference, ≥50 turns sharpening off
    pub detail: f32,
    /// high values restrict sharpening to strong edges
    pub masking: f32,
}

impl Default for Sharpen {
    fn default() -> Self {
        Self { amount: 0.0, radius: 10.0, detail: 25.0, masking: 0.0 }
    }
}

/// 降噪. On the interface: 明亮度 0..100 = 0, 明亮度细节 0..100 = 50, 明亮度对比度 0..100 = 0,
/// 颜色 0..100 = 0, 颜色平滑度 0..100 = 50.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Denoise {
    pub luminance: f32,
    /// high values let more texture survive the luminance smoothing
    pub luminance_detail: f32,
    /// adds back local contrast after the luminance smoothing
    pub luminance_contrast: f32,
    pub color: f32,
    /// high values smooth colour noise over a wider area
    pub color_smoothness: f32,
}

impl Default for Denoise {
    fn default() -> Self {
        Self { luminance: 0.0, luminance_detail: 50.0, luminance_contrast: 0.0, color: 0.0, color_smoothness: 50.0 }
    }
}

/// The whole 细节 panel.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Detail {
    pub sharpen: Sharpen,
    pub denoise: Denoise,
}

impl Default for Detail {
    fn default() -> Self {
        Self { sharpen: Sharpen::default(), denoise: Denoise::default() }
    }
}

impl Detail {
    pub fn is_identity(&self) -> bool {
        self.sharpen.amount <= 0.0 && self.denoise.luminance <= 0.0 && self.denoise.color <= 0.0
    }

    /// Noise reduction followed by sharpening; None when both are at their defaults.
    ///
    /// `scale` is the resolution of `img` relative to the resolution the sliders were set at
    /// (full size / preview size); pixel sized settings grow with it so a preview tuned look
    /// survives a full size export.
    pub fn apply(&self, img: &ImageF, scale: f32) -> Option<ImageF> {
        if self.is_identity() {
            return None;
        }
        let mut cur = img.clone_par();
        self.apply_in_place(&mut cur, scale);
        Some(cur)
    }

    pub(crate) fn apply_in_place(&self, cur: &mut ImageF, scale: f32) {
        let scale = scale.max(0.01);
        denoise_in_place(cur, &self.denoise, scale);
        sharpen_in_place(cur, &Sharpen { radius: self.sharpen.radius * scale, ..self.sharpen });
    }
}

/// Mid-scale luminance contrast and fine chroma suppression are independent.
/// Preserve high-contrast edges and use the existing row filters to bound memory.
pub(crate) fn texture_and_moire(img: &mut ImageF, params: &crate::params::Params, scale: f32) {
    let texture = params.detail_texture.clamp(-100., 100.) * 0.01;
    let moire = clamp01(params.detail_moire * 0.01);
    if texture == 0.0 && moire == 0.0 { return; }
    let sigma = (scale * 2.4).clamp(0.6, 8.);
    let broad = gaussian_rows(img, sigma);
    let fine = (texture != 0.).then(|| gaussian_rows(img, sigma * 0.28));
    img.par_rows_mut().enumerate().for_each_init(
        || (Vec::new(), Vec::new()), |(a, b), (y, row)| {
            let low = broad.row(y, a);
            let mid = fine.as_ref().map(|f| f.row(y, b));
            for (x, px) in row.chunks_exact_mut(3).enumerate() {
                let i = 3 * x;
                let high_y = luma([px[0], px[1], px[2]]);
                let low_y = luma([low[i], low[i + 1], low[i + 2]]);
                let detail = high_y - low_y;
                let protect = 1.0 - smoothstep(0.06, 0.25, detail.abs());
                let lift = mid.map_or(0.0, |m| {
                    (luma([m[i], m[i + 1], m[i + 2]]) - low_y) * texture * protect
                });
                // Move the chroma toward its local mean without blurring luma.
                for k in 0..3 {
                    let chroma = low[i + k] + detail - px[k];
                    px[k] = clamp01(px[k] + lift + moire * protect * chroma);
                }
            }
        });
}

const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

pub(crate) fn luma(c: [f32; 3]) -> f32 {
    c[0] * LUMA[0] + c[1] * LUMA[1] + c[2] * LUMA[2]
}

fn sharpen_in_place(cur: &mut ImageF, s: &Sharpen) -> bool {
    if s.amount <= 0.0 {
        return false;
    }
    let gain = s.amount / 100.0 * SHARPEN_GAIN * detail_gain(s.detail);
    if gain <= 0.0 {
        return false;
    }
    let sigma = sharpen_sigma(s.radius);
    let blur = gaussian_rows(cur, sigma);
    let tm = clamp01(s.masking / 100.0) * 0.2;
    cur.par_rows_mut().enumerate().for_each_init(Vec::new, |scratch, (y, row)| {
        let brow = blur.row(y, scratch);
        for (o, b) in row.chunks_exact_mut(3).zip(brow.chunks_exact(3)) {
            let d = [o[0] - b[0], o[1] - b[1], o[2] - b[2]];
            let mut w = gain;
            if tm > 0.0 {
                let m = d[0].abs().max(d[1].abs()).max(d[2].abs());
                w *= smoothstep(tm, 3.0 * tm, m);
            }
            o[0] = clamp01(o[0] + d[0] * w);
            o[1] = clamp01(o[1] + d[1] * w);
            o[2] = clamp01(o[2] + d[2] * w);
        }
    });
    true
}

/// Unsharp mask on all channels: out = x + (x − blur)·gain. `gain` is small and the blur radius
/// is fixed at about 0.65 px, which is what the original does (see the module comment).
pub fn sharpen(img: &ImageF, s: &Sharpen) -> Option<ImageF> {
    if s.amount <= 0.0 || s.amount / 100.0 * SHARPEN_GAIN * detail_gain(s.detail) <= 0.0 {
        return None;
    }
    let mut out = img.clone_par();
    sharpen_in_place(&mut out, s);
    Some(out)
}

/// Equivalent gain of the original at 数量=100, 细节=25. 80 gives k≈0.67, 150 gives k≈1.26.
/// Calibrated on the 5 corpus photos (tmp/corpus/golden), where the original's response is a
/// little broader than a σ=0.65 grating measurement suggests.
const SHARPEN_GAIN: f32 = 0.96;

/// 高斯半径 of the blur the sharpening subtracts. The original's 半径 slider is flat up to 10
/// (0 and 10 produce byte identical output), then grows: 30 → 1.35 px, 100 → ~4 px.
fn sharpen_sigma(radius: f32) -> f32 {
    (0.65 + (radius - 10.0).max(0.0) * 0.035).clamp(0.45, 4.5)
}

/// 细节 works as a gain factor, not as a threshold: 0 → 1.83×, 25 (default) → 1×, ≥50 → off
/// (measured on photos and on gratings: the original stops sharpening completely at 50).
fn detail_gain(detail: f32) -> f32 {
    let d = clamp01(detail / 100.0);
    if d >= 0.5 {
        0.0
    } else {
        1.0 + 0.83 * (0.25 - d).max(0.0) / 0.25
    }
}

/// Luminance noise is smoothed with a range-limited low-pass (a bilateral on the luma plane, that
/// is what the original behaves like), colour noise with a plain blur of the chroma only.
pub fn denoise(img: &ImageF, d: &Denoise, scale: f32) -> Option<ImageF> {
    if clamp01(d.luminance / 100.0) <= 0.0 && clamp01(d.color / 100.0) <= 0.0 {
        return None;
    }
    let mut cur = img.clone_par();
    denoise_in_place(&mut cur, d, scale);
    Some(cur)
}

fn denoise_in_place(cur: &mut ImageF, d: &Denoise, scale: f32) {
    let lum = clamp01(d.luminance / 100.0);
    let col = clamp01(d.color / 100.0);
    if lum > 0.0 {
        let detail = clamp01(d.luminance_detail / 100.0);
        let f = (1.6 - 1.2 * detail) * scale.max(0.01);
        let sigma = (0.65 + 2.0 * lum) * f;
        let delta = filters::bilateral_luma_delta(cur, sigma, 0.25);
        cur.par_px_mut().enumerate().for_each(|(i, o)| {
            let di = delta[i];
            o[0] = clamp01(o[0] + di);
            o[1] = clamp01(o[1] + di);
            o[2] = clamp01(o[2] + di);
        });
        drop(delta);
        let contrast = clamp01(d.luminance_contrast / 100.0);
        if contrast > 0.0 {
            let cur_luma = cur.luma(LUMA);
            let wide_luma = crate::skin::blur_plane_mono(&cur_luma, cur.w, cur.h, sigma * 2.0);
            cur.par_px_mut().enumerate().for_each(|(i, o)| {
                let g = (cur_luma[i] - wide_luma[i]) * contrast;
                o[0] = clamp01(o[0] + g);
                o[1] = clamp01(o[1] + g);
                o[2] = clamp01(o[2] + g);
            });
        }
    }
    if col > 0.0 {
        let sigma = (1.0 + clamp01(d.color_smoothness / 100.0) * 6.0) * scale.max(0.01);
        let blur = gaussian_rows(cur, sigma);
        cur.par_rows_mut().enumerate().for_each_init(Vec::new, |scratch, (y, row)| {
            let brow = blur.row(y, scratch);
            for (o, b) in row.chunks_exact_mut(3).zip(brow.chunks_exact(3)) {
                let (ya, yb) = (luma([o[0], o[1], o[2]]), luma([b[0], b[1], b[2]]));
                o[0] = clamp01(ya + (o[0] - ya) * (1.0 - col) + (b[0] - yb) * col);
                o[1] = clamp01(ya + (o[1] - ya) * (1.0 - col) + (b[1] - yb) * col);
                o[2] = clamp01(ya + (o[2] - ya) * (1.0 - col) + (b[2] - yb) * col);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_and_chroma_controls_match_preview_and_export() {
        use crate::{params::Params, engine::{self, Assets, Engine}, liquify::Liquify};
        let mut img = ImageF::new(37, 17);
        for i in 0..img.n() {
            let v = if i % 2 == 0 { 0.1 } else { -0.1 };
            let y = if i % 37 < 20 { 0.5 } else { 0.56 };
            img.set(i, [y + v, y - v * LUMA[0] / LUMA[1], y]);
        }
        let mut params = Params { detail_moire: 95.0, ..Default::default() };
        let mut filtered = img.clone();
        texture_and_moire(&mut filtered, &params, 1.);
        assert!((filtered.get(8)[0] - 0.5).abs() < 0.02);
        for i in 0..img.n() {
            assert!((luma(img.get(i)) - luma(filtered.get(i))).abs() < 1e-5);
        }
        params.detail_texture = 70.;
        let mut engine = Engine::new();
        engine.set_source(img.clone());
        let assets = Assets::default();
        let preview = engine.render(&params, &assets, 1.).unwrap();
        assert_ne!(preview.data, filtered.data);
        let out = engine::process(&img, &params, &assets, 1., &Liquify::default(), None).unwrap();
        assert_eq!(preview.data, out.data);
    }

    fn step(w: usize, h: usize, lo: f32, hi: f32) -> ImageF {
        let mut img = ImageF::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.set(y * w + x, [if x < w / 2 { lo } else { hi }; 3]);
            }
        }
        img
    }

    fn noisy_flat(w: usize, h: usize, base: [f32; 3], amp: f32) -> (ImageF, f32) {
        let mut img = ImageF::new(w, h);
        let mut state = 12345u32;
        let mut sum2 = 0.0f32;
        for i in 0..w * h {
            let mut c = base;
            for v in c.iter_mut() {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = (state >> 8) as f32 / 8388608.0 - 1.0;
                *v += n * amp;
                sum2 += n * n * amp * amp;
            }
            img.set(i, c);
        }
        (img, (sum2 / (w * h * 3) as f32).sqrt())
    }

    #[test]
    fn defaults_are_identity() {
        assert!(Detail::default().is_identity());
        assert!(Detail::default().apply(&step(16, 16, 0.2, 0.8), 1.0).is_none());
        assert_eq!(Sharpen::default().radius, 10.0);
        assert_eq!(Denoise::default().luminance_detail, 50.0);
    }

    #[test]
    fn sharpening_steepens_an_edge_and_keeps_flat_areas() {
        let img = step(32, 16, 0.3, 0.6);
        // 细节=25 is the default; the original stops sharpening at 细节 ≥ 50 (measured on photos)
        let out = sharpen(&img, &Sharpen { amount: 100.0, detail: 25.0, ..Default::default() }).unwrap();
        let at = |i: &ImageF, x: usize| i.get(8 * 32 + x)[0];
        // flat interiors are untouched, pixels next to the edge move away from the other side
        assert!((at(&out, 4) - 0.3).abs() < 1e-5 && (at(&out, 28) - 0.6).abs() < 1e-5);
        assert!(at(&out, 15) < 0.3 && at(&out, 16) > 0.6);
        assert!(out.data.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn masking_stops_amplifying_fine_noise() {
        let (img, std) = noisy_flat(48, 48, [0.5; 3], 0.02);
        let plain = sharpen(&img, &Sharpen { amount: 150.0, detail: 25.0, ..Default::default() }).unwrap();
        let masked = sharpen(&img, &Sharpen { amount: 150.0, detail: 25.0, masking: 100.0, ..Default::default() }).unwrap();
        let err = |o: &ImageF| o.data.iter().zip(&img.data).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(err(&plain) > std * 0.5, "unmasked sharpening must move the noise: {}", err(&plain));
        assert!(err(&masked) < err(&plain) * 0.05, "masked: {} plain: {}", err(&masked), err(&plain));
    }

    #[test]
    fn luminance_denoise_flattens_noise_but_keeps_edges() {
        let (img, _std) = noisy_flat(64, 64, [0.5; 3], 0.03);
        let d = Denoise { luminance: 100.0, ..Default::default() };
        let out = denoise(&img, &d, 1.0).unwrap();
        // 亮度降噪只搬亮度差，色度噪声留给「颜色」滑杆（原版也是两个独立滑杆），
        // 所以这里量亮度通道，而不是逐通道。
        let lstd = |i: &ImageF| {
            let v: Vec<f32> = (0..64 * 64).map(|k| luma(i.get(k))).collect();
            let m = v.iter().sum::<f32>() / v.len() as f32;
            (v.iter().map(|a| (a - m) * (a - m)).sum::<f32>() / v.len() as f32).sqrt()
        };
        let (before, after) = (lstd(&img), lstd(&out));
        assert!(after < before * 0.35, "luma noise {before} -> {after}");

        // 原版的亮度降噪是普通低通（120/255 的台阶被摊到 ~4 px），所以这里只要求远离台阶处不被改动
        let edge = step(48, 24, 0.2, 0.8);
        let kept = denoise(&edge, &d, 1.0).unwrap();
        let at = |i: &ImageF, x: usize| i.get(12 * 48 + x)[1];
        assert!((at(&kept, 14) - 0.2).abs() < 0.01 && (at(&kept, 34) - 0.8).abs() < 0.01, "{:?} {:?}", at(&kept, 14), at(&kept, 34));
    }

    #[test]
    fn colour_denoise_flattens_chroma_but_keeps_luma_detail() {
        // grey patches of different lightness carrying independent colour noise
        let mut img = ImageF::new(48, 32);
        let mut state = 777u32;
        let mut chroma2 = 0.0f32;
        for y in 0..32 {
            for x in 0..48 {
                let yv = if x < 24 { 0.3 } else { 0.6 };
                let mut c = [0.0f32; 3];
                let mut s = 0.0f32;
                for v in c.iter_mut() {
                    state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                    let n = (state >> 8) as f32 / 8388608.0 - 1.0;
                    *v = yv + n * 0.08;
                    s += *v;
                }
                let mean = s / 3.0;
                chroma2 += c.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / 3.0;
                img.set(y * 48 + x, c);
            }
        }
        let chroma_before = (chroma2 / (48 * 32) as f32).sqrt();
        let out = denoise(&img, &Denoise { color: 100.0, ..Default::default() }, 1.0).unwrap();
        let mut chroma2 = 0.0f32;
        for i in 0..48 * 32 {
            let c = out.get(i);
            let m = c.iter().sum::<f32>() / 3.0;
            chroma2 += c.iter().map(|v| (v - m) * (v - m)).sum::<f32>() / 3.0;
        }
        let chroma_after = (chroma2 / (48 * 32) as f32).sqrt();
        assert!(chroma_after < chroma_before * 0.2, "chroma {chroma_before} -> {chroma_after}");
        // the lightness noise is not the colour denoiser's job: it survives unchanged
        let luma_std = |i: &ImageF| {
            let v: Vec<f32> = (0..48 * 32).map(|k| luma(i.get(k))).collect();
            let m = v.iter().sum::<f32>() / v.len() as f32;
            (v.iter().map(|a| (a - m) * (a - m)).sum::<f32>() / v.len() as f32).sqrt()
        };
        let (before, after) = (luma_std(&img), luma_std(&out));
        assert!((after / before - 1.0).abs() < 0.15, "luma noise {before} -> {after}");
        assert!((luma(out.get(8 * 48 + 10)) - 0.3).abs() < 0.2);
    }
}
