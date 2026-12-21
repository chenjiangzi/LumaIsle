use crate::image::{clamp01, ImageF};
use std::path::PathBuf;

pub fn model_path() -> Option<PathBuf> {
    #[cfg(feature = "ort")]
    { crate::onnx::find_model("LUMA_DENOISE_MODEL", &["models/oidn_rt_ldr_small.onnx", "models/rt_ldr_small.onnx"], &[]) }
    #[cfg(not(feature = "ort"))]
    { None }
}

pub fn apply(image: &ImageF, strength: u8) -> Result<ImageF, String> {
    if strength == 0 { return Ok(image.clone()); }
    let model = model_path().ok_or("AI 降噪缺少 models/oidn_rt_ldr_small.onnx")?;
    let small = image.fit_within(2048);
    const ALIGN: usize = 32;
    let w = small.w.div_ceil(ALIGN) * ALIGN;
    let h = small.h.div_ceil(ALIGN) * ALIGN;
    let mut input = vec![0.; w * h * 3];
    for y in 0..h { for x in 0..w {
        let p = small.get(y.min(small.h - 1) * small.w + x.min(small.w - 1));
        let i = y * w + x;
        for c in 0..3 { input[c * w * h + i] = p[c]; }
    }}
    let out = crate::onnx::run(&model, [1, 3, h as i64, w as i64], input)
        .map_err(|e| format!("AI 降噪失败：{e}"))?;
    let (_, values, shape) = out.first().ok_or("AI 降噪模型没有输出")?;
    if shape.as_slice() != [1, 3, h, w] || values.len() != w * h * 3 {
        return Err(format!("AI 降噪输出尺寸异常：{shape:?}"));
    }
    let t = strength as f32 / 100.;
    let mut clean = ImageF::new(small.w, small.h);
    for y in 0..small.h { for x in 0..small.w {
        let i = y * w + x;
        let old = small.get(y * small.w + x);
        clean.set(y * small.w + x, std::array::from_fn(|c| clamp01(old[c] + t * (values[c * w * h + i] - old[c]))));
    }}
    if small.w == image.w && small.h == image.h { return Ok(clean); }
    let up = clean.resize(image.w, image.h);
    let mix = 0.70 * t;
    let mut result = image.clone();
    for i in 0..result.n() {
        let old = image.get(i); let next = up.get(i);
        result.set(i, std::array::from_fn(|c| clamp01(old[c] + mix * (next[c] - old[c]))));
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
}
