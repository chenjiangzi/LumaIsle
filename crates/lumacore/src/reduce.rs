//! 第 1 组的 `reduce_*` 三项：祛黑眼圈 / 祛抬头纹 / 祛法令纹。
//!
//! 原版这三项不是 ONNX 模型，而是 **dlib-68 点 + 几何区域图 + 内容自适应强度图**
//! （native 符号：`reduce_dark_circles_sys(... full_object_detection ...)`、
//! `reduce_nasolabial_folds_sys`、`buildRegionStrengthMap`、`buildMaskAlpha /
//! dilateMask / blurH / blurV`）。所以这里的结构也是三步：
//!
//! 1. `masks`：用 dlib-68 语义点（`facemesh::dlib68`）搭出三块软区域；黑眼圈的下沿
//!    再按画面内容自适应（眼袋深就留深，见 `dark_depth`），对应原版区域图本身也是
//!    跟着内容走的；
//! 2. 强度图：在区域内按内容算 0..1——褶皱深、局部反差大的地方才接近 1，
//!    干净皮肤接近 0（原版「有的图只改 24 px」就是这一步）；
//! 3. `apply`：`out = I + g·s·max(0, blur(I) − I)`，把**比局部均值暗**的像素补亮。
//!
//! 方向由实测确认：native 的 delta 与 `blur(I) − I` 的相关是 **+0.8~+0.9**，
//! 与 `−(blur(I) − I)` 是负的——它不是对称压对比度，而是单向补光（暗褶/暗斑提亮），
//! 所以这里不再对亮像素做压暗。单像素步长封顶：原版 max 只有 3–19 级
//! （13f79f 法令纹上的痘 102 级除外，这里 cap 0.35 ≈ 89 级）。

use rayon::prelude::*;

use crate::color::smoothstep;
use crate::facemesh::dlib68;
use crate::image::{clamp01, ImageF};
use crate::makeup::polygon_mask;
use crate::skin::luma;

/// dlib-68 语义点，换成像素坐标。
pub struct Frame68 {
    p: Vec<[f32; 2]>,
}

impl Frame68 {
    /// 由 478 网格（0..1 归一化坐标）得到 68 点像素坐标；点位不足时返回 None。
    pub fn from_facemesh(lm: &[[f32; 2]], w: usize, h: usize) -> Option<Frame68> {
        let d = dlib68(lm)?;
        Some(Frame68 { p: d.iter().map(|q| [q[0] * w as f32, q[1] * h as f32]).collect() })
    }

    pub fn points(&self) -> &[[f32; 2]] {
        &self.p
    }

    fn at(&self, i: usize) -> [f32; 2] {
        self.p.get(i).copied().unwrap_or([0.0, 0.0])
    }

    /// 两眼外眼角之间的跨度，用作所有几何尺度的单位（原版的区域也按脸宽缩放）。
    fn eye_span(&self) -> f32 {
        let (a, b) = (self.at(36), self.at(45));
        ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt().max(8.0)
    }
}

/// 一条沿下眼睑的软带：`rim` 从内眼角排到外眼角，上/下沿按线性插值分别加厚。
fn band(
    rim: &[[f32; 2]],
    ew: f32,
    (top_in, top_out): (f32, f32),
    (bot_in, bot_out): (f32, f32),
    xmargin: f32,
) -> Vec<[f32; 2]> {
    if rim.len() < 2 {
        return Vec::new();
    }
    let d = if rim[0][0] >= rim[rim.len() - 1][0] { 1.0 } else { -1.0 };
    let mut line = Vec::with_capacity(rim.len() + 2);
    line.push([rim[0][0] + d * xmargin * ew, rim[0][1]]);
    line.extend_from_slice(rim);
    let last = rim[rim.len() - 1];
    line.push([last[0] - d * xmargin * ew, last[1]]);
    let n = line.len();
    let mut up = Vec::with_capacity(n);
    let mut dn = Vec::with_capacity(n);
    for (i, q) in line.iter().enumerate() {
        let t = i as f32 / (n - 1) as f32;
        up.push([q[0], q[1] - (top_in + (top_out - top_in) * t) * ew]);
        dn.push([q[0], q[1] + (bot_in + (bot_out - bot_in) * t) * ew]);
    }
    dn.reverse();
    up.extend(dn);
    up
}

/// 黑眼圈区域：下眼睑下方的一条月牙带（两眼的带取并集，再扣掉眼睛本身）。
///
/// 尺度实测自 native：带的纵向范围是「下眼睑往下 0.05…0.36 眼跨度」（下沿自适应），
/// 横向比两眼外眼角再多 0.1 眼跨度；外眼角一侧略收但不再贴到睫毛上。
///
/// 上沿从**下眼睑稍下方**开始（`top = +0.05`，不是贴着眼睑）：native 在 023a22
/// 上的改动 bbox 只有 53 px 高，落在眼袋上而**不含睫毛/眼线**；旧版从眼睑往上
/// 0.02 眼跨度开始，把睫毛的高反差整条算了进去，那里每像素被推到 20–38 级，
/// 而 native 的最大改动只有 6–19 级。
///
/// 下沿按画面内容自适应：原版 `buildRegionStrengthMap` 的改动带跟着眼袋的实际
/// 深度走——023a22（眼袋浅）native 只动到眼睑下 ~0.22 眼跨度，13f79f（眼袋深）
/// 动到 0.45 以上，同一套固定几何卡不住两端。这里用「宽带上不同深度的暗度剖面」
/// 决定下沿：从内部往外每 0.10 眼跨度一档，看该档里「比 0.06 长边局部均值暗多少」
/// 的平均值，取到最深的、暗度仍达最暗档 55% 的那一档为止。
pub fn dark_circles(f: &Frame68, w: usize, h: usize) -> Vec<f32> {
    dark_circles_with(f, w, h, None)
}

/// 同 `dark_circles`，但可以拿画面内容决定下沿深度（处理时走这一条）。
pub fn dark_circles_with(f: &Frame68, w: usize, h: usize, img: Option<&ImageF>) -> Vec<f32> {
    let ew = f.eye_span();
    let bot = dark_depth(f, ew, w, h, img);
    let mut out = vec![0.0f32; w * h];
    for rim in [[39usize, 40, 41, 36], [45, 46, 47, 42]] {
        let pts: Vec<[f32; 2]> = rim.iter().map(|&i| f.at(i)).collect();
        // 内眼角一侧厚、外眼角一侧收窄：原版的改动带集中在眼袋上，
        // 外眼角只剩睫毛/眼线的伪反差（实测 023a22 的 px≥3 只在 x560–718）。
        let poly = band(&pts, ew, (0.05, 0.05), bot, 0.10);
        let m = polygon_mask(w, h, &poly, (0.08 * ew).max(1.0));
        for i in 0..out.len() {
            if m[i] > out[i] {
                out[i] = m[i];
            }
        }
    }
    // 眼睛本身不参与（否则睫毛/眼线的高反差会被当成黑眼圈）
    for eye in [[36usize, 37, 38, 39, 40, 41], [42, 43, 44, 45, 46, 47]] {
        let pts: Vec<[f32; 2]> = eye.iter().map(|&i| f.at(i)).collect();
        let m = polygon_mask(w, h, &pts, (0.02 * ew).max(1.0));
        for i in 0..out.len() {
            out[i] = (out[i] - m[i]).max(0.0);
        }
    }
    out
}

/// 眼袋有多深就留多深：返回 `band` 的 `(内眼角侧, 外眼角侧)` 下沿（单位：眼跨度）。
///
/// 没给画面时（单元测试、无模型）退回固定的 `(0.26, 0.22)`。
fn dark_depth(f: &Frame68, ew: f32, w: usize, h: usize, img: Option<&ImageF>) -> (f32, f32) {
    /// 每档 0.10 眼跨度厚，从 `top` 往下的三个深度上限。
    const SLABS: [f32; 3] = [0.16, 0.26, 0.36];
    const FALLBACK: (f32, f32) = (0.26, 0.22);
    let Some(img) = img else { return FALLBACK };
    if img.w != w || img.h != h || w * h == 0 {
        return FALLBACK;
    }
    let long = w.max(h) as f32;
    let blurred = luma_plane(&crate::image::gaussian(img, 0.06 * long));
    let raw = luma_plane(img);
    let dark: Vec<f32> = (0..w * h).map(|i| (blurred[i] - raw[i]).max(0.0)).collect();
    let dark = box_plane(&dark, w, h, (0.02 * long).max(1.0));
    let mut means = [0.0f32; SLABS.len()];
    let mut prev = vec![0.0f32; w * h];
    for (k, &t1) in SLABS.iter().enumerate() {
        let mut cur = vec![0.0f32; w * h];
        for rim in [[39usize, 40, 41, 36], [45, 46, 47, 42]] {
            let pts: Vec<[f32; 2]> = rim.iter().map(|&i| f.at(i)).collect();
            let m = polygon_mask(w, h, &band(&pts, ew, (0.05, 0.05), (t1, t1), 0.10), 0.0);
            for i in 0..cur.len() {
                if m[i] > cur[i] {
                    cur[i] = m[i];
                }
            }
        }
        let mut sum = 0.0f64;
        let mut n = 0.0f64;
        for i in 0..w * h {
            let wgt = (cur[i] - prev[i]).max(0.0) as f64;
            if wgt > 0.0 {
                sum += wgt * dark[i] as f64;
                n += wgt;
            }
        }
        means[k] = if n > 0.0 { (sum / n) as f32 } else { 0.0 };
        prev = cur;
    }
    let peak = means.iter().cloned().fold(0.0f32, f32::max);
    if peak <= 1e-5 {
        return FALLBACK;
    }
    let mut cut = SLABS[0];
    for (k, &t1) in SLABS.iter().enumerate() {
        if means[k] >= 0.55 * peak {
            cut = t1;
        }
    }
    (cut.max(0.20), (cut - 0.04).max(0.16))
}

/// 抬头纹区域：眉线以上到发际线之间的一片。
///
/// 发际线没有点位，用「眉—下巴」距离估计；下沿抬高一点避开眉毛本身，再扣掉眼睛。
pub fn forehead(f: &Frame68, w: usize, h: usize) -> Vec<f32> {
    let brow: Vec<[f32; 2]> = (17..=26).map(|i| f.at(i)).collect();
    let mean_y = brow.iter().map(|q| q[1]).sum::<f32>() / brow.len() as f32;
    let span = (f.at(8)[1] - mean_y).max(8.0);
    // 发际线按「眉—下巴」估计；只取额头上半段会被头发污染，这里取 0.5 倍并收窄，
    // 让区域停在额头皮肤上（原版在这 5 张图上只在 0465d6 的**背景**头发上动过，
    // 那是它 dlib 点位跑偏的伪影，不复刻）。
    let height = 0.50 * span;
    let side = 0.06 * span;
    let mut line: Vec<[f32; 2]> = brow.iter().map(|q| [q[0], q[1] - 0.06 * span]).collect();
    let mut top: Vec<[f32; 2]> = line.iter().map(|q| [q[0], q[1] - height]).collect();
    let last = line.len() - 1;
    line[0][0] -= side;
    line[last][0] += side;
    top[0][0] -= side;
    top[last][0] += side;
    top.reverse();
    line.extend(top);
    let mut out = polygon_mask(w, h, &line, (0.10 * span).max(1.0));
    for eye in [[36usize, 37, 38, 39, 40, 41], [42, 43, 44, 45, 46, 47]] {
        let pts: Vec<[f32; 2]> = eye.iter().map(|&i| f.at(i)).collect();
        let m = polygon_mask(w, h, &pts, (0.03 * span).max(1.0));
        for i in 0..out.len() {
            out[i] = (out[i] - m[i]).max(0.0);
        }
    }
    out
}

/// 法令纹区域：鼻翼 → 嘴角的一条软带（两侧取并集），扣掉嘴唇。
///
/// native 的改动带在鼻翼外侧到嘴角下方，不碰鼻梁轮廓与唇线，
/// 所以这里把嘴部多边形挖掉，带的宽度按实测取 0.10 眼跨度。
pub fn nasolabial(f: &Frame68, w: usize, h: usize) -> Vec<f32> {
    let ew = f.eye_span();
    let mut out = vec![0.0f32; w * h];
    for (ala, mouth) in [(31usize, 48usize), (35, 54)] {
        let a = [f.at(ala)[0], f.at(ala)[1] - 0.12 * ew];
        let b = [f.at(mouth)[0], f.at(mouth)[1] + 0.05 * ew];
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = (dx * dx + dy * dy).sqrt().max(1e-3);
        let n = [-dy / len * 0.10 * ew, dx / len * 0.10 * ew];
        let quad = [
            [a[0] + n[0], a[1] + n[1]],
            [b[0] + n[0], b[1] + n[1]],
            [b[0] - n[0], b[1] - n[1]],
            [a[0] - n[0], a[1] - n[1]],
        ];
        let m = polygon_mask(w, h, &quad, (0.06 * ew).max(1.0));
        for i in 0..out.len() {
            if m[i] > out[i] {
                out[i] = m[i];
            }
        }
    }
    let lips: Vec<[f32; 2]> = (48..60).map(|i| f.at(i)).collect();
    let lips = polygon_mask(w, h, &lips, (0.03 * ew).max(1.0));
    for i in 0..out.len() {
        out[i] = (out[i] - lips[i]).max(0.0);
    }
    out
}

/// 三项各自的形态：局部均值的尺度、内容门限、增益、单像素封顶。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recipe {
    /// 局部均值的 sigma，按长边比例
    pub sigma: f32,
    /// 内容门限：|I − blur(I)| 低于 lo 完全不动，高于 hi 满强度
    pub gate: (f32, f32),
    /// 强度图：从局部反差算一张图——`(模糊 sigma, lo, hi, 底数, 顶值)`，None = 只用门限
    pub region: Option<(f32, f32, f32, f32, f32)>,
    /// 肤色门限 `(模糊 sigma, 权重)`：头发、背景不参与（黑眼圈不设，灰度图也要能提亮）
    pub skin: Option<(f32, f32)>,
    /// 强度图的锐化指数：>1 时只有强度高的地方保留、中等强度被压掉（减少 px 摊大饼）
    pub power: f32,
    /// 最大混合量
    pub gain: f32,
    /// 单像素单通道步长上限（0..1）
    pub cap: f32,
}

/// 黑眼圈：内容门限先筛出「局部暗块」，强度图再把成片区域连起来。
const DARK: Recipe = Recipe {
    sigma: 0.012,
    gate: (0.0, 0.0001),
    region: Some((0.05, 0.012, 0.05, 0.0, 1.0)),
    skin: None,
    // 2.5 次幂把 023a22 那种「整条眼袋都中等强度」的分布压成只有最强处保留：
    // px≥3 从 3.3× native 降到 1.9×，而 0465d6/a10987 的量级仍在 0.6–1.5×。
    power: 2.5,
    // gain/cap 按 5 图重标（`tmp/fix_g1/calib.py`）：cap 从 0.15（38 级）收到 0.06
    // （15 级），与 native 的 max 6–19 级对齐；mask 按眼袋深度自适应、上沿不再带睫毛。
    // 结果 5 图 mean 0.72–1.03×、px≥3 0.51–1.92×、相关 0.37–0.68。
    gain: 0.65,
    cap: 0.06,
};

/// 抬头纹：额头上「暗的细线」；本语料里原版只在 0465d6 的背景头发上动过（点位跑偏），
/// 真实额头是干净的，所以这里保持保守，宁可不动。
const FOREHEAD: Recipe = Recipe {
    sigma: 0.010,
    gate: (0.0, 0.0001),
    region: Some((0.05, 0.04, 0.15, 0.0, 1.0)),
    skin: Some((0.008, 1.0)),
    power: 1.0,
    gain: 0.19,
    cap: 0.10,
};

/// 法令纹：原生在 13f79f 上的改动是**单向提亮**（暗的褶/痘被补光），
/// 且强度图只在成片的暗反差上非零——所以 gain 很大、cap 也放宽到 0.35。
const NASOLABIAL: Recipe = Recipe {
    sigma: 0.012,
    gate: (0.0, 0.0001),
    region: Some((0.05, 0.05, 0.12, 0.0, 1.0)),
    skin: None,
    power: 1.0,
    gain: 3.8,
    cap: 0.35,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    DarkCircles,
    ForeheadWrinkles,
    NasolabialFolds,
}

impl Item {
    pub fn recipe(self) -> Recipe {
        match self {
            Item::DarkCircles => DARK,
            Item::ForeheadWrinkles => FOREHEAD,
            Item::NasolabialFolds => NASOLABIAL,
        }
    }

    pub fn mask(self, f: &Frame68, w: usize, h: usize) -> Vec<f32> {
        match self {
            Item::DarkCircles => dark_circles(f, w, h),
            Item::ForeheadWrinkles => forehead(f, w, h),
            Item::NasolabialFolds => nasolabial(f, w, h),
        }
    }

    /// 同 `mask`，但带上画面：黑眼圈用它按眼袋深度自适应下沿。
    pub fn mask_with_img(self, f: &Frame68, img: &ImageF) -> Vec<f32> {
        match self {
            Item::DarkCircles => dark_circles_with(f, img.w, img.h, Some(img)),
            other => other.mask(f, img.w, img.h),
        }
    }
}

/// 单通道的三次盒式模糊（三次盒 ≈ 高斯，半径 = sigma），复用并行 O(1) `image::box_mean`。
fn box_plane(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let r = sigma.round().max(1.0) as usize;
    let a = crate::image::box_mean(src, w, h, r);
    let b = crate::image::box_mean(&a, w, h, r);
    crate::image::box_mean(&b, w, h, r)
}

pub fn luma_plane(img: &ImageF) -> Vec<f32> {
    img.par_rows()
        .flat_map_iter(|row| row.chunks_exact(3).map(|p| luma([p[0], p[1], p[2]])))
        .collect()
}

/// 0..1 的强度图：区域内的内容决定，干净区域≈0。
///
/// - 黑眼圈：`dark = max(0, blur_big(I) − I)`（区域比周围暗多少），
/// - 抬头纹 / 法令纹：`|blur(I) − I|`（褶皱/细线的反差幅度）。
///
/// 都先按 `region.0` 模糊成一片（原版 `blurH / blurV` 的等价物），再 smoothstep
/// 归一化；最后乘逐像素门限，把平坦皮肤的噪声挡掉。
fn strength_map(img: &ImageF, mask: &[f32], r: Recipe, local_l: &[f32], l: &[f32]) -> Vec<f32> {
    let (w, h) = (img.w, img.h);
    let long = w.max(h) as f32;
    let detail: Vec<f32> = (0..w * h).map(|i| local_l[i] - l[i]).collect();
    let skin = match r.skin {
        None => None,
        Some((sigma, weight)) => {
            let blurred = crate::image::gaussian(img, (sigma * long).max(1.0));
            Some((weight, blurred))
        }
    };
    let region = match r.region {
        None => vec![1.0f32; w * h],
        Some((sigma_r, lo, hi, base, top)) => {
            let content: Vec<f32> = detail.iter().map(|t| t.abs()).collect();
            let blurred = box_plane(&content, w, h, (sigma_r * long).max(1.0));
            blurred.iter().map(|c| base + (top - base) * smoothstep(lo, hi, *c)).collect()
        }
    };
    (0..w * h)
        .map(|i| {
            if mask[i] <= 0.0 {
                return 0.0;
            }
            let gate = smoothstep(r.gate.0, r.gate.1, detail[i].abs());
            let skin = match &skin {
                None => 1.0,
                Some((weight, blurred)) => {
                    let p = blurred.get(i);
                    1.0 - weight + weight * crate::skin::skin_weight(p)
                }
            };
            let s = gate * region[i] * mask[i] * skin;
            if r.power == 1.0 { s } else { s.powf(r.power) }
        })
        .collect()
}

/// 调试用：把强度图导出（实际处理不经过它）。
#[doc(hidden)]
pub fn strength_for_debug(img: &ImageF, mask: &[f32], r: Recipe) -> Vec<f32> {
    let w = img.w;
    let long = w.max(img.h) as f32;
    let local = crate::image::gaussian(img, (r.sigma * long).max(1.0));
    let local_l = luma_plane(&local);
    let l = luma_plane(img);
    strength_map(img, mask, r, &local_l, &l)
}

/// 在一张图的一块区域里压局部对比度（`out = I + g·s·(blur − I)`）。
pub fn apply(img: &ImageF, mask: &[f32], r: Recipe) -> Option<ImageF> {
    let (w, h) = (img.w, img.h);
    if r.gain <= 0.0 || w * h == 0 || mask.len() != w * h {
        return None;
    }
    let long = w.max(h) as f32;
    let local = crate::image::gaussian(img, (r.sigma * long).max(1.0));
    let local_l = luma_plane(&local);
    let l = luma_plane(img);
    let strength = strength_map(img, mask, r, &local_l, &l);
    // 全部改动都不到 1/255 级时直接返回 None：8bit 输出里本来就不会有任何变化，
    // 也避免在完全干净的图上留下无法与 JPEG 噪声区分的一层 ±1（3be5b6 就是这种图）。
    let max_step = (0..w * h)
        .map(|i| ((local_l[i] - l[i]).max(0.0) * strength[i] * r.gain).min(r.cap))
        .fold(0.0f32, f32::max);
    if max_step < 1.0 / 255.0 {
        return None;
    }
    let mut out = img.clone();
    out.par_rows_mut().enumerate().for_each(|(y, row)| {
        for (x, o) in row.chunks_exact_mut(3).enumerate() {
            let i = y * w + x;
            let s = strength[i];
            if s <= 1e-3 {
                continue;
            }
            // 单向：只补「比局部均值暗」的像素（原版的 delta 与 +t 的相关是 +0.8~+0.9，
            // 与 −t 是负的——它不做对称压对比度，只把暗褶/暗斑提亮）。
            let dark = (local_l[i] - l[i]).max(0.0);
            let step = (dark * s * r.gain).min(r.cap);
            if step <= 1e-4 {
                continue;
            }
            for ch in 0..3 {
                o[ch] = clamp01(o[ch] + step);
            }
        }
    });
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: usize, h: usize, c: [f32; 3]) -> ImageF {
        let mut img = ImageF::new(w, h);
        for i in 0..w * h {
            img.set(i, c);
        }
        img
    }

    #[test]
    fn a_flat_region_is_left_alone() {
        // 完全平的皮肤：强度图必须是 0（原版在干净图上只改 24 px）
        let img = flat(96, 96, [0.8, 0.66, 0.56]);
        let mask = vec![1.0f32; 96 * 96];
        assert!(apply(&img, &mask, NASOLABIAL).is_none(), "flat skin must stay untouched");
        assert!(apply(&img, &mask, FOREHEAD).is_none(), "flat skin must stay untouched");
    }

    #[test]
    fn a_dark_line_is_brightened_and_a_light_line_stays() {
        // 原版是单向补光：暗线提亮，亮线不动（实测 delta 与 −t 的相关为负）
        let (w, h) = (128, 64);
        let mut img = flat(w, h, [0.8, 0.66, 0.56]);
        for x in 20..108 {
            img.set(24 * w + x, [0.70, 0.57, 0.49]);
            img.set(40 * w + x, [0.88, 0.74, 0.64]);
        }
        let mask = vec![1.0f32; w * h];
        let mut r = NASOLABIAL;
        r.region = None;
        let out = apply(&img, &mask, r).expect("changed");
        assert!(luma(out.get(24 * w + 64)) > luma(img.get(24 * w + 64)), "暗线被提亮");
        assert_eq!(out.get(40 * w + 64), img.get(40 * w + 64), "亮线不动");
        assert_eq!(out.get(2 * w + 2), img.get(2 * w + 2), "远处不动");
    }

    /// 一张正面脸的 68 点（归一化），用来测几何区域。
    fn face68(w: usize, h: usize) -> Frame68 {
        let mut p = vec![[0.5f32, 0.5]; 68];
        for (i, q) in p.iter_mut().enumerate() {
            *q = if i < 17 {
                let t = i as f32 / 16.0;
                [0.25 + 0.5 * t, 0.72 + 0.10 * ((t - 0.5) * 2.0).powi(2)]
            } else if i < 22 {
                [0.34 + 0.025 * (i - 17) as f32, 0.30]
            } else if i < 27 {
                [0.58 + 0.025 * (i - 22) as f32, 0.30]
            } else if i < 31 {
                [0.50, 0.36 + 0.035 * (i - 27) as f32]
            } else if i < 36 {
                [0.42 + 0.04 * (i - 31) as f32, 0.56]
            } else if i < 42 {
                let a = std::f32::consts::TAU * (i - 36) as f32 / 6.0;
                [0.38 - 0.05 * a.cos(), 0.40 + 0.018 * a.sin()]
            } else if i < 48 {
                let a = std::f32::consts::TAU * (i - 42) as f32 / 6.0;
                [0.62 + 0.05 * a.cos(), 0.40 + 0.018 * a.sin()]
            } else if i < 60 {
                let a = std::f32::consts::TAU * (i - 48) as f32 / 12.0;
                [0.50 + 0.08 * a.cos(), 0.68 + 0.03 * a.sin()]
            } else {
                let a = std::f32::consts::TAU * (i - 60) as f32 / 8.0;
                [0.50 + 0.05 * a.cos(), 0.68 + 0.02 * a.sin()]
            };
        }
        let mut mesh = vec![[0.0f32; 2]; 478];
        for (i, q) in p.iter().enumerate() {
            mesh[crate::facemesh::DLIB68[i]] = *q;
        }
        Frame68::from_facemesh(&mesh, w, h).expect("68")
    }

    fn bottom_row(m: &[f32], w: usize) -> usize {
        (0..m.len()).filter(|i| m[*i] > 0.5).map(|i| i / w).max().unwrap_or(0)
    }

    #[test]
    fn masks_stay_near_the_face() {
        // 验证三块区域都落在脸内、且黑眼圈在眼下方、额头在眉上方、法令纹在鼻口之间
        let f = face68(400, 400);
        for item in [Item::DarkCircles, Item::ForeheadWrinkles, Item::NasolabialFolds] {
            let m = item.mask(&f, 400, 400);
            assert!(m.iter().any(|v| *v > 0.5), "{item:?} 应该有区域");
            let on = m.iter().filter(|v| **v > 0.5).count();
            assert!(on > 0 && on < 400 * 400 / 4, "{item:?} 区域不应铺满整张脸");
            let cy = (0..400 * 400).filter(|i| m[*i] > 0.5).map(|i| i / 400).sum::<usize>() as f32
                / on as f32;
            match item {
                Item::DarkCircles => assert!(cy > 160.0, "黑眼圈在眼下 y={cy}"),
                Item::ForeheadWrinkles => assert!(cy < 120.0, "额头在眉上 y={cy}"),
                Item::NasolabialFolds => assert!((200.0..300.0).contains(&cy), "法令纹在鼻口之间 y={cy}"),
            }
        }
    }

    #[test]
    fn dark_depth_follows_the_under_eye_bag() {
        // 原版 `buildRegionStrengthMap` 的区域跟着眼袋的实际深度走；这里验证
        // 画面里眼袋越深，`dark_depth` 给的下沿越深（平坦皮肤退回固定值）。
        let f = face68(400, 400);
        let ew = f.eye_span();
        let flat_img = flat(400, 400, [0.80, 0.66, 0.56]);
        let shallow = dark_circles_with(&f, 400, 400, Some(&flat_img));
        let mut deep_img = flat_img.clone();
        // 眼下方 0.10–0.45 眼跨度的一片暗带（模拟深眼袋）
        let rim = f.at(41)[1].max(f.at(36)[1]);
        for y in (rim + 0.10 * ew) as usize..(rim + 0.45 * ew) as usize {
            for x in 100..300 {
                deep_img.set(y * 400 + x, [0.55, 0.45, 0.38]);
            }
        }
        let deep = dark_circles_with(&f, 400, 400, Some(&deep_img));
        let (bs, bd) = (bottom_row(&shallow, 400), bottom_row(&deep, 400));
        assert!(
            bd as f32 >= bs as f32 + 0.06 * ew,
            "眼袋深时下沿应更长：flat {bs} vs bag {bd} (ew {ew})"
        );
    }

    #[test]
    fn frame68_rejects_short_landmarks() {
        assert!(Frame68::from_facemesh(&[[0.5f32, 0.5]; 100], 10, 10).is_none());
    }
}
