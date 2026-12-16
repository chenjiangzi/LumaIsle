//! AI 仿色（第 3 组）：把参考图的影调与颜色分布迁移到目标图。
//!
//! 原版这一组吃一张参考图（`setReferenceImage` / `reference_image`），按四个滑杆控制：
//! `color_match_strength`（总强度）、`color_match_tone`（影调）、
//! `color_match_color`（颜色）、`color_match_use_regions`（分区）。
//!
//! 实现是经典的统计量迁移（Reinhard 等人的做法）：在 Oklab 里把目标图的均值/标准差
//! 往参考图靠，再按三个权重分别作用在 L（影调）与 a/b（颜色）上。
//! 分区模式先用肤色蒙版分开「皮肤 / 非皮肤」，各自迁移一套统计量。

use crate::color::{oklab_to_rgb, rgb_to_oklab};
use crate::image::{clamp01, ImageF};

/// 一组统计量：每通道的均值与标准差。
#[derive(Clone, Copy)]
struct Stats {
    mean: [f32; 3],
    std: [f32; 3],
}

fn stats_of(img: &ImageF, keep: impl Fn(usize) -> bool) -> Option<Stats> {
    let mut n = 0f64;
    let mut sum = [0f64; 3];
    let mut sum2 = [0f64; 3];
    for i in 0..img.w * img.h {
        if !keep(i) {
            continue;
        }
        let lab = rgb_to_oklab(img.get(i));
        for c in 0..3 {
            let v = lab[c] as f64;
            sum[c] += v;
            sum2[c] += v * v;
        }
        n += 1.0;
    }
    if n < 16.0 {
        return None;
    }
    let mean = [sum[0] / n, sum[1] / n, sum[2] / n];
    let mut std = [1.0f32; 3];
    for c in 0..3 {
        let var = (sum2[c] / n - mean[c] * mean[c]).max(0.0);
        std[c] = (var.sqrt() as f32).max(1e-4);
    }
    Some(Stats {
        mean: [mean[0] as f32, mean[1] as f32, mean[2] as f32],
        std,
    })
}

/// 仿色参数。
#[derive(Clone, Copy, Debug)]
pub struct Match {
    /// 0..100，总强度
    pub strength: f32,
    /// 0..100，影调（L）
    pub tone: f32,
    /// 0..100，颜色（a/b）
    pub color: f32,
    /// 0/1，是否分区（皮肤 / 非皮肤分别迁移）
    pub regions: bool,
}

impl Match {
    pub fn is_identity(&self) -> bool {
        self.strength <= 0.0 || (self.tone <= 0.0 && self.color <= 0.0)
    }
}

/// 把参考图的分布迁移到 `img` 上；参考图为空时返回 None。
pub fn apply(img: &ImageF, reference: &ImageF, m: &Match) -> Option<ImageF> {
    if m.is_identity() {
        return None;
    }
    let s = (m.strength / 100.0).clamp(0.0, 1.0);
    let w_tone = s * (m.tone / 100.0).clamp(0.0, 1.0);
    let w_colour = s * (m.color / 100.0).clamp(0.0, 1.0);

    // 参考图统计量：整图；分区模式下再算皮肤部分（不足 16 像素时退回整图统计量，避免偏黑）
    let ref_all = stats_of(reference, |_| true)?;
    let ref_skin = if m.regions {
        stats_of(reference, |i| is_skin(reference, i))
    } else {
        None
    };

    // 目标图统计量
    let tgt_all = stats_of(img, |_| true)?;
    let tgt_skin = if m.regions {
        stats_of(img, |i| is_skin(img, i))
    } else {
        None
    };

    let transfer = |src: Stats, dst: Stats, lab: [f32; 3], weights: [f32; 3]| -> [f32; 3] {
        let mut out = lab;
        for c in 0..3 {
            if weights[c] <= 0.0 {
                continue;
            }
            let ratio = (dst.std[c] / src.std[c]).clamp(0.25, 4.0);
            let mapped = (lab[c] - src.mean[c]) * ratio + dst.mean[c];
            out[c] = lab[c] + (mapped - lab[c]) * weights[c];
        }
        out
    };

    let mut out = img.clone();
    for i in 0..img.w * img.h {
        let p = img.get(i);
        let lab = rgb_to_oklab(p);
        // 分区：皮肤用皮肤统计量，其余用整图统计量
        let (src, dst) = match (&tgt_skin, &ref_skin) {
            (Some(ts), Some(rs)) if is_skin(img, i) => (*ts, *rs),
            _ => (tgt_all, ref_all),
        };
        let mapped = transfer(src, dst, lab, [w_tone, w_colour, w_colour]);
        let c = oklab_to_rgb(mapped);
        out.set(i, [clamp01(c[0]), clamp01(c[1]), clamp01(c[2])]);
    }
    Some(out)
}

/// 粗判肤色（与 `skin::skin_weight` 同源的 YCbCr 盒子，这里只要一个布尔）。
fn is_skin(img: &ImageF, i: usize) -> bool {
    let p = img.get(i);
    let (r, g, b) = (p[0] * 255.0, p[1] * 255.0, p[2] * 255.0);
    let cb = 128.0 - 0.168736 * r - 0.331264 * g + 0.5 * b;
    let cr = 128.0 + 0.5 * r - 0.418688 * g - 0.081312 * b;
    (52.0..126.0).contains(&cb) && (136.0..173.0).contains(&cr)
}
