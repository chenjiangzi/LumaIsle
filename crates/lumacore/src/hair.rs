//! 碎发（stray_hairs）的模型层（suif_xf）。

#[cfg(feature = "ort")]
use std::path::{Path, PathBuf};

#[cfg(feature = "ort")]
use crate::{image::ImageF, onnx};

/// 找 suif_xf 模型：环境变量 → 可执行文件同目录 → 开发目录。
#[cfg(feature = "ort")]
pub fn default_model() -> Option<PathBuf> {
    onnx::find_model(
        "LUMAISLE_SUIF",
        &["suif_xf.onnx", "models/suif_xf.onnx"],
        &[
            "tmp/models/suif_xf.onnx",
            "crates/lumaisle/assets/suif_xf.onnx",
        ],
    )
}

/// 整图尺度的碎发掩膜与填充图：`(mask 0..1, fill)`，尺寸与原图一致。
#[cfg(feature = "ort")]
pub fn stray_hairs(img: &ImageF, model: &Path) -> Result<(Vec<f32>, ImageF), String> {
    onnx::run_padded64_pair(img, model, "suif_xf", "mask_logits", "fill", true)
}

/// 把碎发位置换成 `fill`；`strength` 是滑杆 / 100。
#[cfg(feature = "ort")]
pub fn apply_stray_hairs(
    img: &ImageF,
    mask: &[f32],
    fill: &ImageF,
    strength: f32,
) -> Option<ImageF> {
    onnx::blend_mask(img, mask, fill, strength, false)
}

/// Remove thin isolated strands or small specks against a smooth background.
/// Only bridge pixels between two similar, background-side samples. Face and
/// clothing interiors remain protected even at full strength.
pub(crate) fn clean_edges(
    img: &ImageF,
    out: &mut ImageF,
    person: &[f32],
    strength: f32,
    hair_only: bool,
) {
    use rayon::prelude::*;
    let (w, h) = (img.w, img.h);
    if w < 9 || h < 9 || person.len() != img.n() || strength <= 0. {
        return;
    }
    let radius = (w.max(h) / 1200 + 1).clamp(2, 6);
    let margin = (radius * 6).min((w.min(h) - 1) / 2);
    let delta = |a: [f32; 3], b: [f32; 3]| {
        (a[0] - b[0])
            .abs()
            .max((a[1] - b[1]).abs())
            .max((a[2] - b[2]).abs())
    };
    let steps = [1, w, w + 1, w - 1];
    out.par_px_mut().enumerate().for_each(|(i, dst)| {
        let (x, y) = (i % w, i / w);
        if x < margin || y < margin || x + margin >= w || y + margin >= h || person[i] > 0.46 {
            return;
        }
        if hair_only
            && !steps.iter().any(|step| {
                let d = step * margin;
                person[i + d].max(person[i - d]) > 0.7
            })
        {
            return;
        }
        let src = img.get(i);
        let mut best = 0.;
        let mut target = src;
        for step in steps {
            let d = radius * step;
            if person[i - d] > 0.15 || person[i + d] > 0.15 {
                continue;
            }
            let (a, b) = (img.get(i - d), img.get(i + d));
            let texture = delta(a, b)
                .max(delta(a, img.get(i - d - step)))
                .max(delta(b, img.get(i + d + step)));
            if texture > 0.055 {
                continue;
            }
            let mid = [
                (a[0] + b[0]) * 0.5,
                (a[1] + b[1]) * 0.5,
                (a[2] + b[2]) * 0.5,
            ];
            let residual = crate::skin::luma(mid) - crate::skin::luma(src);
            if hair_only && residual < 0.06 {
                continue;
            }
            let score =
                crate::color::smoothstep(0.035, 0.145, residual.abs()) * (1. - texture / 0.055);
            if score > best {
                best = score;
                target = mid;
            }
        }
        if best > 0. {
            let mix = best * (1. - person[i] * 1.8).clamp(0., 1.) * strength.clamp(0., 1.) * 0.90;
            for k in 0..3 {
                dst[k] = src[k] + (target[k] - src[k]) * mix;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matte_strands_protect_interior_and_far_background() {
        let mut img = ImageF::from_vec(100, 80, vec![0.7; 100 * 80 * 3]);
        let mut mask = vec![0.; img.n()];
        for y in 0..80 {
            for x in 35..65 {
                mask[y * 100 + x] = 1.;
            }
            for x in [29, 50, 83] {
                img.set(y * 100 + x, [0.18; 3]);
            }
        }
        let mut out = img.clone();
        clean_edges(&img, &mut out, &mask, 1., true);
        assert!(out.get(4029)[0] > 0.55);
        assert_eq!(out.get(4050), img.get(4050));
        assert_eq!(out.get(4083), img.get(4083));
    }
}
