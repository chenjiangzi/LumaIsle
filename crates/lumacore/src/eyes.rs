//! 眼神增强（第 5 组）：亮眼 + 去红眼。
//!
//! 原版这一组靠人脸关键点定位眼球，再对巩膜做提亮。这里用同源的 478 点网格：
//! 在眼睛多边形内按亮度判定巩膜（眼白亮、虹膜与睫毛暗），只对它提亮。
//!
//! 亮度标定：原版 `whitening_eyes=100` 在 5 张语料上的实测效果是「向白色混合」，
//! 混合系数 k 只跟像素亮度线性相关（023a22 按亮度分箱实测：luma 0.33→k 0.12、
//! 0.53→k 0.48、0.73→k 0.70、0.83→k 0.87），在眼区内拟合为
//! **k ≈ 1.6·(luma − 0.22)**（截断到 0..1），单张图改动量 mean 0.005–0.066、
//! px(≥3) 738–3500、max 49–109。所以这里直接照这个线性关系实现，滑杆线性缩放。
//!
//! `remove_red_eyes`：原版在语料上实测是 no-op（单独设 100 与基准逐像素相同），
//! 但那是因为它没有红眼特征可去。这里按红眼的真实特征实现：眼区里「红通道显著高于
//! 绿蓝、且绿蓝本身很暗」（闪光灯红瞳孔）的像素才处理，去饱和并压低红通道。

use crate::color::{oklab_to_rgb, rgb_to_oklab};
use crate::image::{clamp01, ImageF};
use crate::makeup::{polygon_mask, EYE_LEFT, EYE_RIGHT};
use crate::skin::luma;

/// 巩膜掩膜的斜率与膝点：k = clamp(SLOPE·(luma − KNEE), 0, 1)，实测自原版（见文件头）。
const WHITEN_SLOPE: f32 = 1.6;
const WHITEN_KNEE: f32 = 0.22;

/// 把 478 点网格换算成图像像素坐标。
fn pick_px(lm: &[[f32; 2]], idx: &[usize], w: usize, h: usize) -> Vec<[f32; 2]> {
    idx.iter()
        .filter_map(|&i| lm.get(i))
        .map(|p| [p[0] * w as f32, p[1] * h as f32])
        .collect()
}

/// 两眼的多边形掩膜（0..1），原版由关键点给出同样的区域。
fn eye_polygons(lm: &[[f32; 2]], w: usize, h: usize) -> Vec<f32> {
    let l = polygon_mask(w, h, &pick_px(lm, EYE_LEFT, w, h), 0.0);
    let r = polygon_mask(w, h, &pick_px(lm, EYE_RIGHT, w, h), 0.0);
    l.iter().zip(&r).map(|(a, b)| a.max(*b)).collect()
}

/// 巩膜掩膜（0..1）。`lm` 是归一化坐标的 478 点。
///
/// 掩膜 = 眼多边形 ∩ 亮度斜坡：眼白亮所以权重高，虹膜/睫毛暗所以自然被排除。
/// **不能**再要求低饱和 —— 暖光/低色温的照片里眼白本身就是橙红的
/// （实测 13f79f 的巩膜 RGB 是 204,117,64），加饱和门会把整组效果抹掉。
pub fn sclera_mask(img: &ImageF, lm: &[[f32; 2]]) -> Vec<f32> {
    let (w, h) = (img.w, img.h);
    let eyes = eye_polygons(lm, w, h);
    let unit = (w.max(h) as f32 / 3000.0).max(0.05);
    if eyes.iter().sum::<f32>() < 16.0 {
        return vec![0.0; w * h];
    }
    let mut raw = vec![0.0f32; w * h];
    for i in 0..w * h {
        if eyes[i] <= 0.05 {
            continue;
        }
        let k = (WHITEN_SLOPE * (luma(img.get(i)) - WHITEN_KNEE)).clamp(0.0, 1.0);
        raw[i] = k * eyes[i];
    }
    crate::skin::blur_plane(&raw, w, h, (0.6 * unit).max(0.5))
}

/// 提亮眼白；`amount` 是 0..100 的滑杆。返回 None 表示不做。
pub fn whiten_eyes(img: &ImageF, lm: &[[f32; 2]], amount: f32) -> Option<ImageF> {
    if amount <= 0.0 {
        return None;
    }
    let k = (amount / 100.0).clamp(0.0, 1.0);
    let mask = sclera_mask(img, lm);
    let mut out = img.clone();
    let mut any = false;
    for i in 0..img.w * img.h {
        let t = mask[i] * k;
        if t <= 1e-4 {
            continue;
        }
        let p = img.get(i);
        // 向白色混合：实测原版三通道的混合系数一致，所以不是「Oklab 提亮 + 减饱和」
        out.set(i, [clamp01(p[0] + (1.0 - p[0]) * t), clamp01(p[1] + (1.0 - p[1]) * t), clamp01(p[2] + (1.0 - p[2]) * t)]);
        any = true;
    }
    any.then_some(out)
}

/// 去红眼；`amount` 是 0..100 的滑杆。返回 None 表示不做。
///
/// 红眼 = 闪光灯打穿瞳孔后，只有红通道被眼底血管反射照亮：
/// 所以要求「红通道显著高于绿蓝」**并且**「绿蓝本身很暗」（更亮的红色是肤色/巩膜，
/// 不能碰）。命中后把红通道压到绿蓝的水平，再抹掉残余饱和度。
pub fn remove_red_eyes(img: &ImageF, lm: &[[f32; 2]], amount: f32) -> Option<ImageF> {
    if amount <= 0.0 {
        return None;
    }
    let k0 = (amount / 100.0).clamp(0.0, 1.0);
    let eyes = eye_polygons(lm, img.w, img.h);
    let mut out = img.clone();
    let mut any = false;
    for i in 0..img.w * img.h {
        if eyes[i] <= 0.05 {
            continue;
        }
        let p = img.get(i);
        let mx = p[1].max(p[2]);
        let red = p[0] - mx;
        if red <= 0.0 {
            continue;
        }
        // 红眼特征：相对红色足够强、绿蓝本身暗，而且绿蓝几乎相等
        // （真红眼是瞳孔里的血红，绿/蓝对称；暖光下的眼睑/睫毛阴影是橙的，绿≫蓝，不能碰）
        let strong = smoothstep(0.25, 0.45, red / p[0].max(1e-3));
        let dark = 1.0 - smoothstep(0.30, 0.50, mx);
        let neutral = 1.0 - smoothstep(0.06, 0.16, (p[1] - p[2]).abs());
        let gate = strong * dark * neutral * eyes[i];
        if gate <= 1e-4 {
            continue;
        }
        let k = k0 * gate;
        // 压低红通道到绿蓝的水平
        let mut q = [p[0] - red * k, p[1], p[2]];
        // 再按 k 去饱和，抹掉残留的红色调
        let mut lab = rgb_to_oklab(q);
        let shrink = 1.0 - 0.7 * k;
        lab[1] *= shrink;
        lab[2] *= shrink;
        let rgb = oklab_to_rgb(lab);
        q = [rgb[0], rgb[1], rgb[2]];
        out.set(i, [clamp01(q[0]), clamp01(q[1]), clamp01(q[2])]);
        any = true;
    }
    any.then_some(out)
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    if b <= a {
        return if x >= b { 1.0 } else { 0.0 };
    }
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一张脸的两只眼：眼区多边形比眼白大（含眼皮/睫毛），左眼是红眼、右眼是正常暗瞳。
    fn eye_image() -> (ImageF, Vec<[f32; 2]>) {
        let (w, h) = (128usize, 96usize);
        let mut img = ImageF::new(w, h);
        for i in 0..w * h {
            img.set(i, [0.20, 0.15, 0.12]);
        }
        // 眼白：左 x30..60、右 x68..98，y44..52
        for (x0, x1) in [(30usize, 60usize), (68, 98)] {
            for y in 44..52 {
                for x in x0..x1 {
                    img.set(y * w + x, [0.55, 0.52, 0.48]);
                }
            }
        }
        // 瞳孔：左眼红眼（亮红、绿蓝很暗），右眼正常暗瞳
        for y in 45..51 {
            for x in 42..50 {
                img.set(y * w + x, [0.62, 0.06, 0.06]);
            }
            for x in 78..86 {
                img.set(y * w + x, [0.10, 0.10, 0.10]);
            }
        }
        // 478 点只需要两个眼的轮廓（椭圆 16 边形；眼区比眼白高，包含眼皮）
        let mut lm = vec![[0.5f32, 0.5]; 478];
        let ellipse = |cx: f32, cy: f32, rx: f32, ry: f32, k: usize| {
            let a = std::f32::consts::TAU * k as f32 / 16.0;
            [cx + rx * a.cos(), cy - ry * a.sin()]
        };
        for (k, &i) in EYE_LEFT.iter().enumerate() {
            lm[i] = ellipse(45.0 / 128.0, 48.0 / 96.0, 0.14, 0.12, k);
        }
        for (k, &i) in EYE_RIGHT.iter().enumerate() {
            lm[i] = ellipse(83.0 / 128.0, 48.0 / 96.0, 0.14, 0.12, k);
        }
        (img, lm)
    }

    #[test]
    fn whitening_lifts_the_eye_whites_only() {
        let (img, lm) = eye_image();
        let out = whiten_eyes(&img, &lm, 100.0).expect("changed");
        let before = img.get(48 * 128 + 35);
        let white = out.get(48 * 128 + 35);
        assert!(white[0] > before[0] + 0.05, "巩膜被提亮：{white:?} vs {before:?}");
        // 向白色混合，三通道的比例一致
        let k = (white[0] - before[0]) / (1.0 - before[0]);
        assert!((k - (white[1] - before[1]) / (1.0 - before[1])).abs() < 0.02, "三通道同比例");
        assert!(out.get(5 * 128 + 5) == img.get(5 * 128 + 5), "眼睛外面不动");
        assert!(whiten_eyes(&img, &lm, 0.0).is_none());
    }

    #[test]
    fn red_eyes_lose_their_red_and_nothing_else_moves() {
        let (img, lm) = eye_image();
        let out = remove_red_eyes(&img, &lm, 100.0).expect("changed");
        let pupil = out.get(48 * 128 + 46);
        assert!(pupil[0] < 0.35, "红瞳孔的红通道被压下去：{pupil:?}");
        assert!(pupil[0] - pupil[1].max(pupil[2]) < 0.05, "不再显著偏红：{pupil:?}");
        assert!(out.get(48 * 128 + 35) == img.get(48 * 128 + 35), "正常的巩膜不动");
        assert!(out.get(48 * 128 + 82) == img.get(48 * 128 + 82), "正常暗瞳不动");
        assert!(out.get(5 * 128 + 5) == img.get(5 * 128 + 5), "眼睛外面不动");
        assert!(remove_red_eyes(&img, &lm, 0.0).is_none());
    }

    #[test]
    fn warm_shadows_in_the_eye_are_not_red_eye() {
        // 暖光下眼睑/睫毛的暗橙像素（绿远大于蓝）是真红眼的天敌，不能动
        let (mut img, lm) = eye_image();
        for y in 45..51 {
            for x in 42..50 {
                img.set(y * 128 + x, [0.51, 0.17, 0.0]);
            }
        }
        assert!(remove_red_eyes(&img, &lm, 100.0).is_none(), "暗橙不是红眼");
    }
}
