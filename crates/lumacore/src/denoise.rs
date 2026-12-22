use crate::image::{clamp01, ImageF};
use std::path::PathBuf;

pub fn model_path() -> Option<PathBuf> {
    #[cfg(feature = "ort")]
    {
        crate::onnx::find_model(
            "LUMA_DENOISE_MODEL",
            &["models/oidn_rt_ldr_small.onnx", "models/rt_ldr_small.onnx"],
            &[],
        )
    }
    #[cfg(not(feature = "ort"))]
    {
        None
    }
}

pub fn apply(image: &ImageF, strength: u8) -> Result<ImageF, String> {
    apply_region(image, strength, false, [0, 0, image.w, image.h])
}

/// Process the exact same tile grid for 1:1 previews and full-size output.
/// Only tiles intersecting the requested rectangle incur an inference.
pub(crate) fn apply_region(
    image: &ImageF,
    strength: u8,
    portrait: bool,
    region: [usize; 4],
) -> Result<ImageF, String> {
    let [x, y, w, h] = region;
    if w == 0 || h == 0 || x.saturating_add(w) > image.w || y.saturating_add(h) > image.h {
        return Err("降噪范围无效".into());
    }
    if strength == 0 {
        return Ok(image.crop(x, y, w, h));
    }
    let guard = portrait
        .then(|| crate::local::denoise_detail(image))
        .transpose()?;
    let model = model_path().ok_or("AI 降噪缺少 models/rt_ldr_small.onnx")?;
    process_region(
        image,
        strength,
        region,
        |x, y| {
            guard
                .as_ref()
                .map_or(0., |g| g(x as f32 + 0.5, y as f32 + 0.5))
        },
        |h, w, input| {
            let out = crate::onnx::run(&model, [1, 3, h as i64, w as i64], input)
                .map_err(|e| format!("AI 降噪失败，{e}"))?;
            let (_, values, shape) = out.into_iter().next().ok_or("AI 降噪模型没有输出")?;
            if shape.as_slice() != [1, 3, h, w] || values.len() != 3 * h * w {
                return Err(format!("AI 降噪输出尺寸异常，{shape:?}"));
            }
            Ok(values)
        },
    )
}

fn protect(image: &ImageF, i: usize) -> f32 {
    let (x, y) = (i % image.w, i / image.w);
    if x == 0 || y == 0 || x + 1 == image.w || y + 1 == image.h {
        return 0.;
    }
    let luma = |j| {
        let [r, g, b] = image.get(j);
        r * 0.213 + g * 0.715 + b * 0.072
    };
    let grad = (luma(i + 1) - luma(i - 1))
        .abs()
        .max((luma(i + image.w) - luma(i - image.w)).abs());
    let peak = luma(i);
    let edge = crate::color::smoothstep(0.035, 0.19, grad);
    let lamp = crate::color::smoothstep(0.88, 0.99, peak);
    edge.max(lamp)
}

/// Halo is aligned to the network's 32 px stride. Denoise native pixels,
/// discarding the surrounding receptive field rather than blurring the
/// whole photo down to a 2048 px proxy and then up again.
#[cfg(test)]
fn apply_tiles(
    image: &ImageF,
    strength: u8,
    infer: impl FnMut(usize, usize, Vec<f32>) -> Result<Vec<f32>, String>,
) -> Result<ImageF, String> {
    process_region(image, strength, [0, 0, image.w, image.h], |_, _| 0., infer)
}
fn process_region(
    image: &ImageF,
    strength: u8,
    region: [usize; 4],
    protection: impl Fn(usize, usize) -> f32,
    mut infer: impl FnMut(usize, usize, Vec<f32>) -> Result<Vec<f32>, String>,
) -> Result<ImageF, String> {
    const TILE: usize = 640;
    const HALO: usize = 64;
    if image.w == 0 || image.h == 0 {
        return Err("降噪需要非空图片".into());
    }
    let [rx, ry, rw, rh] = region;
    let mut result = ImageF::new(rw, rh);
    let t = strength.min(100) as f32 * 0.01;
    for top in (ry / TILE * TILE..ry + rh).step_by(TILE) {
        for left in (rx / TILE * TILE..rx + rw).step_by(TILE) {
            let right = (left + TILE).min(image.w);
            let bottom = (top + TILE).min(image.h);
            let (x0, y0) = (left.saturating_sub(HALO), top.saturating_sub(HALO));
            let width = ((right + HALO).min(image.w) - x0).div_ceil(32) * 32;
            let height = ((bottom + HALO).min(image.h) - y0).div_ceil(32) * 32;
            let area = width * height;
            let mut input = vec![0.; area * 3];
            for y in 0..height {
                let row = (y + y0).min(image.h - 1) * image.w;
                for x in 0..width {
                    let px = image.get(row + (x + x0).min(image.w - 1));
                    for k in 0..3 {
                        input[k * area + y * width + x] = px[k];
                    }
                }
            }
            let out = infer(height, width, input)?;
            if out.len() != 3 * area || out.iter().any(|x| !x.is_finite()) {
                return Err("AI 降噪结果异常".into());
            }
            for y in top.max(ry)..bottom.min(ry + rh) {
                for x in left.max(rx)..right.min(rx + rw) {
                    let i = y * image.w + x;
                    let j = (y - y0) * width + x - x0;
                    let p = image.get(i);
                    let amount = t * (1. - 0.75 * protect(image, i)) * (1. - protection(x, y));
                    result.set(
                        (y - ry) * rw + x - rx,
                        std::array::from_fn(|k| {
                            clamp01(p[k] + (out[k * area + j] - p[k]) * amount)
                        }),
                    );
                }
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn off_is_exact() {
        let image = ImageF::from_vec(2, 2, vec![0.2; 12]);
        assert_eq!(apply(&image, 0).unwrap().data, image.data);
    }

    #[test]
    fn detail_preview_straddling_tiles_matches_export_with_protection() {
        let img = ImageF::from_vec(1289, 663, vec![0.36; 1289 * 663 * 3]);
        let guard = |x, y| if x >= 640 && y < 638 { 0.72 } else { 0. };
        let run = |a, b, _| Ok(vec![0.5; a * b * 3]);
        let full = process_region(&img, 60, [0, 0, img.w, img.h], guard, run).unwrap();
        let part = process_region(&img, 60, [622, 599, 191, 61], guard, run).unwrap();
        assert_eq!(part.data, full.crop(622, 599, 191, 61).data);
        assert!(part.get(60)[0] < part.get(0)[0]);
    }
    #[test]
    fn tiled_halo_preserves_odd_sized_image_and_edges() {
        let mut img = ImageF::new(1301, 647);
        for i in 0..img.n() {
            img.set(i, [if i % img.w > 641 { 0.80 } else { 0.16 }, 0.32, 0.2]);
        }
        let mut calls = 0;
        let back = apply_tiles(&img, 90, |h, w, t| {
            assert!(h <= 768 && w <= 768 && h % 32 == 0 && w % 32 == 0);
            calls += 1;
            Ok(t)
        })
        .unwrap();
        assert_eq!(calls, 6);
        assert_eq!(back.data, img.data);
        let edit = apply_tiles(&img, 100, |h, w, _| Ok(vec![0.; w * h * 3])).unwrap();
        assert!(edit.get(640 + img.w)[1] < 0.001);
        assert!(edit.get(642 + img.w)[1] > 0.05);
    }
}
