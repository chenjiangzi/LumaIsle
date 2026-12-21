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
    if strength == 0 {
        return Ok(image.clone());
    }
    let model = model_path().ok_or("AI 降噪缺少 models/rt_ldr_small.onnx")?;
    apply_tiles(image, strength, |h, w, input| {
        let out = crate::onnx::run(&model, [1, 3, h as i64, w as i64], input)
            .map_err(|e| format!("AI 降噪失败，{e}"))?;
        let (_, values, shape) = out.into_iter().next().ok_or("AI 降噪模型没有输出")?;
        if shape.as_slice() != [1, 3, h, w] || values.len() != 3 * h * w {
            return Err(format!("AI 降噪输出尺寸异常，{shape:?}"));
        }
        Ok(values)
    })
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
fn apply_tiles(
    image: &ImageF,
    strength: u8,
    mut infer: impl FnMut(usize, usize, Vec<f32>) -> Result<Vec<f32>, String>,
) -> Result<ImageF, String> {
    const TILE: usize = 640;
    const HALO: usize = 64;
    if image.w == 0 || image.h == 0 {
        return Err("降噪需要非空图片".into());
    }
    let mut result = image.clone();
    let t = strength.min(100) as f32 * 0.01;
    for top in (0..image.h).step_by(TILE) {
        for left in (0..image.w).step_by(TILE) {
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
            for y in top..bottom {
                for x in left..right {
                    let i = y * image.w + x;
                    let j = (y - y0) * width + x - x0;
                    let p = image.get(i);
                    let amount = t * (1. - 0.75 * protect(image, i));
                    result.set(
                        i,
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
