//! Export-only detail recovery. The ESPCN model operates on luminance at 3x;
//! integrate its predictions over the final 2x pixel grid before adding chroma.

use std::{borrow::Cow, path::PathBuf};

use super::ExportSettings;
use crate::{image::{clamp01, ImageF}, skin::blur_plane_mono};

pub fn model_path() -> Option<PathBuf> {
    #[cfg(feature = "ort")]
    {
        crate::onnx::find_model("LUMA_SR_MODEL", &["models/super-resolution-10.onnx"], &["models/super-resolution-10.onnx"])
    }
    #[cfg(not(feature = "ort"))]
    { None }
}

pub fn dimensions(w: usize, h: usize, settings: &ExportSettings) -> Result<(usize, usize), String> {
    if !settings.super_resolution { return Ok((w, h)); }
    if w == 0 || h == 0 { return Err("超分辨率需要有效图片".into()); }
    let edge = settings.long_edge.map(|n| n.max(1) as usize).unwrap_or(usize::MAX);
    let scale = (edge as f64 / w.max(h) as f64).min(2.);
    let dims = ((w as f64 * scale).round().max(1.) as usize,
                (h as f64 * scale).round().max(1.) as usize);
    if dims.0.saturating_mul(dims.1) > 60_000_000 {
        return Err("超分辨率输出超过 6000 万像素，请降低长边上限".into());
    }
    Ok(dims)
}

fn y(rgb: [f32; 3]) -> f32 {
    0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]
}

// Two damped Van Cittert iterations on luminance. Clamp the correction to
// avoid ringing at strong edges and keep the original colour differences.
fn deblur(image: &mut ImageF, amount: u8) {
    let original: Vec<_> = (0..image.n()).map(|i| y(image.get(i))).collect();
    let mut estimate = original.clone();
    let gain = 0.7 * amount.min(100) as f32 / 100.;
    for _ in 0..2 {
        let blurred = blur_plane_mono(&estimate, image.w, image.h, 0.88);
        for ((l, &src), b) in estimate.iter_mut().zip(&original).zip(blurred) {
            let error = src - b;
            let delta = error.signum() * (error.abs() - 0.003).clamp(0., 0.065);
            *l = clamp01(*l + gain * delta);
        }
    }
    for ((rgb, a), b) in image.data.chunks_exact_mut(3).zip(estimate).zip(original) {
        let delta = a - b;
        for c in rgb { *c = clamp01(*c + delta); }
    }
}

pub(super) fn apply(mut image: Cow<'_, ImageF>, settings: &ExportSettings) -> Result<ImageF, String> {
    let dims = dimensions(image.w, image.h, settings)?;
    if settings.deblur > 0 { deblur(image.to_mut(), settings.deblur); }
    if dims == (image.w, image.h) { return Ok(image.into_owned()); }
    if dims.0 <= image.w && dims.1 <= image.h { return Ok(image.resize(dims.0, dims.1)); }
    #[cfg(feature = "ort")]
    {
        let model = model_path().ok_or("超分辨率缺少 models/super-resolution-10.onnx")?;
        let mut output = image.resize(dims.0, dims.1);
        // Eight real source pixels on each side exceed the CNN receptive radius.
        // Replicate only the outer frame edges, never an interior tile edge.
        const TILE: usize = 224;
        const PAD: usize = 8;
        const STRIDE: usize = TILE - 2 * PAD;
        const SIDE: usize = TILE * 3;
        for top in (0..image.h).step_by(STRIDE) {
            for left in (0..image.w).step_by(STRIDE) {
                let mut input = Vec::with_capacity(TILE * TILE);
                for v in top..top+TILE {
                    let row = v.saturating_sub(PAD).min(image.h - 1) * image.w;
                    for u in left..left+TILE {
                        input.push(y(image.get(row + u.saturating_sub(PAD).min(image.w - 1))));
                    }
                }
                let outputs = crate::onnx::run(&model, [1, 1, TILE as i64, TILE as i64], input)
                    .map_err(|e| format!("超分辨率失败：{e}"))?;
                let (_, plane, shape) = outputs.first().ok_or("超分辨率模型没有输出")?;
                if shape != &[1, 1, SIDE, SIDE] || plane.len() != SIDE * SIDE {
                    return Err(format!("超分辨率输出尺寸异常：{shape:?}"));
                }
                let bounds = |start: usize, n: usize, size: usize| {
                    let edge = |v: usize| v.min(n).saturating_mul(size) / n;
                    edge(start)..edge(start + STRIDE)
                };
                let axis = |i: usize, n: usize, size: usize, start: usize| {
                    let pos = ((i as f64 + 0.5) * n as f64 / size as f64 - start as f64 + PAD as f64) * 3. - 0.5;
                    let index = pos.floor() as usize;
                    let t = if size == 2*n {
                        // Each 2x output pixel covers 1.5 predictions on the 3x grid.
                        if i % 2 == 0 { 1./3. } else { 2./3. }
                    } else {
                        pos.fract() as f32
                    };
                    (index, t)
                };
                for v in bounds(top, image.h, output.h) {
                    let (iy, fy) = axis(v, image.h, output.h, top);
                    for u in bounds(left, image.w, output.w) {
                        let (ix, fx) = axis(u, image.w, output.w, left);
                        let i = iy * SIDE + ix;
                        let line = |j: usize| plane[j] + fx * (plane[j+1] - plane[j]);
                        let predicted = line(i) * (1. - fy) + line(i+SIDE) * fy;
                        if !predicted.is_finite() { return Err("超分辨率模型输出无效".into()); }
                        let j = v * output.w + u;
                        let rgb = output.get(j);
                        let delta = clamp01(predicted) - y(rgb);
                        output.set(j, rgb.map(|v| clamp01(v + delta)));
                    }
                }
            }
        }
        Ok(output)
    }
    #[cfg(not(feature = "ort"))]
    { Err("此版本不支持 ONNX 超分辨率".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_enhancement_is_opt_in_respects_final_cap_and_rejects_oversize() {
        let mut s: ExportSettings = serde_json::from_str("{}").unwrap();
        assert!(!s.super_resolution && s.deblur == 0);
        assert_eq!(dimensions(800, 500, &s).unwrap(), (800,500));
        s.super_resolution = true;
        assert_eq!(dimensions(800, 500, &s).unwrap(), (1600,1000));
        assert!(dimensions(6000, 4000, &s).is_err());
        s.long_edge = Some(1200);
        assert_eq!(dimensions(800, 500, &s).unwrap(), (1200,750));
        s.deblur = 40;
        let saved = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<ExportSettings>(&saved).unwrap(), s);
    }

    #[test]
    fn deblur_restores_local_contrast_and_preserves_flat_regions() {
        let mut img = ImageF::new(41, 11);
        for i in 0..img.n() {
            img.set(i, [if i%41 < 20 {0.36} else {0.62};3]);
        }
        let original = img.clone();
        deblur(&mut img, 80);
        assert_eq!(img.get(2), original.get(2));
        assert!(img.get(20)[0]-img.get(19)[0] > 0.26);
        assert!(img.data.iter().all(|&v| (0.0..=1.).contains(&v)));
    }
}
