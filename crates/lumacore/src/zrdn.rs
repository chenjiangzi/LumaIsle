//! 质感磨皮的模型层（zrdn_zg）。
//!
//! 原版 `sub_18007a920` 的流程（反编译所得）：
//! 1. 取肤色 mask 的 `boundingRect` 作为 ROI，图上与 mask 一起裁到这个框；
//! 2. `cvtColor(code=6)` 转灰度、按 ROI 长边缩放到 1024、`convertTo(CV_32F, 1/255)`；
//! 3. 跑 zrdn_zg，输出单通道**有符号残差**（实测约 ±0.015）；
//! 4. 残差乘 `锐度 × 2 / 100`、截到 [-1,1]，再按 mask 混回原图。
//!
//! 因此这里只负责「原图 + 肤色 mask → 整图残差」，混合交给 `skin::apply_with_residual`。

#[cfg(feature = "ort")]
use std::path::{Path, PathBuf};

#[cfg(feature = "ort")]
use crate::{image::ImageF, onnx};

/// 模型边长，与原版一致。
#[cfg(feature = "ort")]
const SIDE: usize = 1024;

/// 找 zrdn_zg 模型：环境变量 → 可执行文件同目录 → 开发目录。
#[cfg(feature = "ort")]
pub fn default_model() -> Option<PathBuf> {
    onnx::find_model(
        "LUMAISLE_ZRDN",
        &["zrdn_zg.onnx", "models/zrdn_zg.onnx"],
        &["tmp/models/zrdn_zg.onnx", "crates/lumaisle/assets/zrdn_zg.onnx"],
    )
}

/// 肤色区域的包围盒 `(x, y, w, h)`；mask 太小时返回 None。
#[cfg(feature = "ort")]
fn mask_box(mask: &[f32], w: usize, h: usize) -> Option<(usize, usize, usize, usize)> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
    let mut any = false;
    for y in 0..h {
        for x in 0..w {
            if mask[y * w + x] > 0.3 {
                any = true;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if !any || x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some((x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

/// 整图尺度的残差平面：ROI 内是模型输出，ROI 外为 0。
///
/// 输入是 **彩色** ROI（实测灰度输入的残差只有彩色的 1/2，且量级也不对），
/// 与原版一样归一化到 0..1。
#[cfg(feature = "ort")]
pub fn texture_residual(img: &ImageF, mask: &[f32], model: &Path) -> Result<Vec<f32>, String> {
    let (w, h) = (img.w, img.h);
    let (bx, by, bw, bh) = mask_box(mask, w, h).ok_or_else(|| "肤色区域为空，跳过质感磨皮".to_string())?;
    let roi = img.crop(bx, by, bw, bh);
    let small = roi.resize(SIDE, SIDE);

    let mut input = vec![0f32; 3 * SIDE * SIDE];
    for i in 0..SIDE * SIDE {
        let p = small.get(i);
        for c in 0..3 {
            input[c * SIDE * SIDE + i] = p[c];
        }
    }
    let outs = onnx::run(model, [1, 3, SIDE as i64, SIDE as i64], input)?;
    let (_, data, dims) = outs.first().ok_or_else(|| "zrdn_zg 没有输出".to_string())?;
    if data.len() != SIDE * SIDE {
        return Err(format!("zrdn_zg 输出尺寸异常：{dims:?}"));
    }

    // 缩回 ROI
    let mut plane = ImageF::new(SIDE, SIDE);
    for i in 0..SIDE * SIDE {
        let v = data[i];
        plane.set(i, [v, v, v]);
    }
    let back = plane.resize(bw, bh);

    let mut out = vec![0f32; w * h];
    for y in 0..bh {
        let row = (by + y) * w + bx;
        for x in 0..bw {
            out[row + x] = back.get(y * bw + x)[0];
        }
    }
    Ok(out)
}
