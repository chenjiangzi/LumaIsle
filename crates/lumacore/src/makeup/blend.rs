//! 妆容调色与原版贴图叠层。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use rayon::prelude::*;

use crate::image::{clamp01, ImageF};
use crate::skin::luma;
use super::masks::*;

fn load_texture_cached(path: &Path) -> Option<Arc<ImageF>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<ImageF>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock() {
        if let Some(hit) = map.get(path) {
            return Some(Arc::clone(hit));
        }
    }
    let img = Arc::new(crate::io::load(path).ok()?.img);
    if let Ok(mut map) = cache.lock() {
        map.insert(path.to_path_buf(), Arc::clone(&img));
    }
    Some(img)
}

/// 口红色表：`(choice, RGB)`，取值与原版 `switch` 常量、JS 的 `lipstickPresets` 一致。
pub const LIPSTICK_COLOURS: &[(f32, [u8; 3])] = &[
    (10.0, [0xde, 0x98, 0x9d]),  // softPink
    (20.0, [0x73, 0x17, 0x11]),  // darkRed
    (30.0, [0xa6, 0x36, 0x36]),  // chinaRed
    (40.0, [0xc3, 0x73, 0x3d]),  // pumpkin
    (50.0, [0xc0, 0x2e, 0x3b]),  // pureRed
    (60.0, [0x85, 0x28, 0x28]),  // mulberry
    (70.0, [0xe0, 0x66, 0x80]),  // pinkPurple
    (80.0, [0xe6, 0x51, 0x21]),  // vibrantOrange
    (90.0, [0xf1, 0x81, 0x57]),  // grapefruit
    (95.0, [0x97, 0x4e, 0x59]),  // dragonFruit
    (100.0, [0xd3, 0x8a, 0x79]), // mapleLeaf
];

/// 染发的 Oklab 偏移：`(choice, ΔL, Δa, Δb)`，掩膜权重 1、`degree=100` 时直接加到 L/a/b 上。
///
/// 实测自原版（`hair_color_choice` = 10…100、`hair_color_degree=100`，基准是全部关闭的参数表）。
/// 做法（`tmp/fix_g7/sweep.py`、`tmp/fix_g7/fit.py`）：对每张语料图把掩膜权重按 0.1 分箱，
/// 看到原版的 Δ 与权重**严格线性**（同一选择下两个很不同的图像给出同一组偏移），
/// 于是为每个 choice 解一个三参数最小二乘：`out = oklab_to_rgb(rgb_to_oklab(base) + w·P)`
/// 拟合原版的 `g7 − base`。只在掩膜 >0.45 的核心区拟合——低权重处每像素位移不到 1/255，
/// 8bit 量化会把表标小（旧表就吃了这个亏：Δb 只有实测的 0.6 倍，还漏了 ΔL）。
///
/// | choice | 10 | 20 | 30 | 40 | 50 | 60 | 70 | 80 | 90 | 100 |
/// |---|---|---|---|---|---|---|---|---|---|---|
/// | ΔL | −.0084 | −.0069 | −.0055 | −.0023 | −.0012 | −.0012 | +.0040 | +.0056 | +.0098 | +.0092 |
/// | Δa | +.0109 | +.0091 | +.0071 | +.0039 | +.0027 | +.0040 | −.0016 | −.0036 | −.0059 | −.0115 |
/// | Δb | −.0191 | −.0151 | −.0113 | −.0069 | −.0056 | −.0007 | +.0049 | +.0086 | +.0121 | +.0113 |
///
/// 关键的一条是 **ΔL**：原版染发同时改明度（冷色选择压暗、暖色选择提亮），
/// 只搬 a/b 会系统性偏弱约一半——这是「表在 tmp/wrinkle-test.jpg 上标、换图就偏弱」的真正原因。
///
/// 为什么是 L/a/b 上的平移而不是色相旋转：暗发（Oklab 色度仅 .01–.03）对旋转几乎无响应，
/// 而实测 Δ 与像素自身的 L/色度基本无关（灰度图 a10987 与彩色图 023a22 拟合出同一组偏移），
/// 说明确实是平移。

/// 口红：`choice` 取色表里的值，`degree` 是 0..100 的滑杆。
pub fn apply_lipstick(img: &ImageF, mask: &[f32], choice: f32, degree: f32) -> Option<ImageF> {
    let c = palette(choice, LIPSTICK_COLOURS)?;
    (degree > 0.0).then(|| tint_with_range(img, mask, c, (degree / 200.0).clamp(0.0, 1.0), 0.25, 0.0, 1.5))
}

/// 染发：按原版的做法在 Oklab 的 L/a/b 上加一组偏移（查 [`HAIR_LAB_OFFSETS`]），再按头发掩膜合成。
///
/// 原版是「`switch(choice)` 选一组色调/饱和/明度偏移」，实测输出等效于 L/a/b 上的定值平移：
/// 同一选择下灰度图与彩色图拟合出同一组偏移，且 Δ 与像素自身的明度、色度无关。
/// 记得原版**同时改明度**（ΔL），只搬 a/b 会弱一半。

/// 妆容贴图目录。
pub fn user_texture_dir() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("LUMAISLE_TEXTURES").map(std::path::PathBuf::from) {
        if !p.as_os_str().is_empty() {
            return Some(p);
        }
    }
    let appdata = std::env::var_os("APPDATA").map(std::path::PathBuf::from)?;
    Some(appdata.join("lumaisle").join("textures"))
}

/// 找一张贴图：先用户目录（扩展包装到这里），再原版目录。

/// 找一张贴图：先用户目录（扩展包装到这里），再原版目录。
pub fn find_texture(name: &str) -> Option<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(dir) = user_texture_dir() {
        dirs.push(dir);
    }
    if let Some(dir) = texture_dir() {
        dirs.push(dir);
    }
    dirs.into_iter().map(|dir| dir.join(name)).find(|path| path.is_file())
}

pub fn texture_dir() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("LUMAISLE_MAKEUP_TEX").map(std::path::PathBuf::from) {
        if p.is_dir() {
            return Some(p);
        }
    }
    let path = std::env::current_exe().ok()?.with_file_name("textures");
    path.is_dir().then_some(path)
}

// ---------------------------------------------------------------------------
// 第 6 组剩余项：区域由网格点位给出，颜色按预设名取（原版这几项是色偏型）。
// ---------------------------------------------------------------------------

/// 椭圆掩膜（中心、半径以像素计）。

pub(super) fn palette(choice: f32, table: &[(f32, [u8; 3])]) -> Option<[f32; 3]> {
    table
        .iter()
        .find(|(c, _)| (*c - choice).abs() < 0.5)
        .map(|(_, rgb)| [rgb[0] as f32 / 255.0, rgb[1] as f32 / 255.0, rgb[2] as f32 / 255.0])
}

/// 眼影：natural / cat / brick / earth / smokyPink / clear / smokyPurple / thick。

/// 眼影：natural / cat / brick / earth / smokyPink / clear / smokyPurple / thick。
pub const EYESHADOW_COLOURS: &[(f32, [u8; 3])] = &[
    (10.0, [0x9c, 0x7b, 0x6a]),
    (20.0, [0x6d, 0x4a, 0x3f]),
    (30.0, [0x8a, 0x4b, 0x3a]),
    (40.0, [0x7a, 0x60, 0x48]),
    (50.0, [0x8f, 0x6a, 0x74]),
    (60.0, [0xb0, 0x96, 0x8a]),
    (70.0, [0x6a, 0x54, 0x6e]),
    (80.0, [0x5a, 0x44, 0x44]),
];

/// 眼线。

/// 眼线。
pub const EYELINER_COLOURS: &[(f32, [u8; 3])] = &[
    (10.0, [0x2a, 0x22, 0x20]),
    (20.0, [0x1e, 0x18, 0x16]),
    (30.0, [0x24, 0x1c, 0x1a]),
    (40.0, [0x18, 0x14, 0x12]),
    (50.0, [0x14, 0x10, 0x0e]),
    (60.0, [0x1a, 0x16, 0x14]),
    (70.0, [0x22, 0x1a, 0x18]),
];

/// 睫毛。

/// 睫毛。
pub const EYELASH_COLOURS: &[(f32, [u8; 3])] = &[
    (10.0, [0x26, 0x1e, 0x1c]),
    (20.0, [0x1a, 0x14, 0x12]),
    (30.0, [0x20, 0x18, 0x16]),
    (40.0, [0x16, 0x12, 0x10]),
    (50.0, [0x12, 0x0e, 0x0c]),
    (60.0, [0x1c, 0x16, 0x14]),
    (70.0, [0x20, 0x1a, 0x18]),
    (80.0, [0x14, 0x10, 0x0e]),
    (90.0, [0x18, 0x14, 0x12]),
    (100.0, [0x1e, 0x18, 0x16]),
    (110.0, [0x24, 0x1e, 0x1c]),
];

/// 瞳孔。

/// 瞳孔。
pub const IRIS_COLOURS: &[(f32, [u8; 3])] = &[
    (10.0, [0x5a, 0x42, 0x30]),
    (20.0, [0x6b, 0x4a, 0x2e]),
    (30.0, [0x7a, 0x7a, 0x7e]),
    (40.0, [0x3d, 0x5b, 0x86]),
    (50.0, [0x3f, 0x6b, 0x4a]),
    (60.0, [0x5d, 0x48, 0x78]),
    (70.0, [0x6f, 0x5a, 0x3a]),
    (80.0, [0x1a, 0x16, 0x14]),
    (90.0, [0x8a, 0x2a, 0x2a]),
    (100.0, [0xa8, 0x86, 0x46]),
    (110.0, [0xb2, 0xb6, 0xc0]),
];

pub const UNDEREYE_COLOURS: &[(f32, [u8; 3])] = &[
    (10.0, [0xdc, 0xc0, 0xb0]),
    (20.0, [0xe2, 0xc4, 0xb6]),
    (30.0, [0xe6, 0xc8, 0xbc]),
    (40.0, [0xee, 0xd6, 0xc4]),
    (50.0, [0xd2, 0xb2, 0xa2]),
    (60.0, [0xe0, 0xc2, 0xb8]),
    (70.0, [0xea, 0xd0, 0xc6]),
    (80.0, [0xc8, 0xa8, 0xa4]),
    (90.0, [0xe4, 0xcc, 0xc0]),
    (100.0, [0xe8, 0xca, 0xbe]),
    (110.0, [0xd8, 0xbc, 0xb0]),
];

/// 腮红。

/// 腮红。
pub const BLUSH_COLOURS: &[(f32, [u8; 3])] = &[
    (10.0, [0xe8, 0x9f, 0xa8]),
    (20.0, [0xe8, 0x8f, 0x7e]),
    (30.0, [0xf0, 0xab, 0x92]),
    (40.0, [0xe8, 0x9a, 0x6a]),
    (50.0, [0xd8, 0x6a, 0x6a]),
    (60.0, [0xb9, 0x86, 0xb0]),
    (70.0, [0xa8, 0x7d, 0x6a]),
    (80.0, [0xe0, 0xa0, 0x96]),
    (90.0, [0xf0, 0xb8, 0xa8]),
    (100.0, [0xd8, 0x9c, 0x94]),
    (110.0, [0xe4, 0xa6, 0x9e]),
];

/// 眉毛：按档位从浅到深。

/// 眉毛：按档位从浅到深。
pub const BROW_COLOURS: &[(f32, [u8; 3])] = &[
    (10.0, [0x8a, 0x72, 0x62]),
    (20.0, [0x6e, 0x58, 0x4a]),
    (30.0, [0x55, 0x42, 0x36]),
    (40.0, [0x3e, 0x30, 0x28]),
    (50.0, [0x2e, 0x24, 0x1e]),
    (60.0, [0x4a, 0x3a, 0x30]),
    (70.0, [0x36, 0x2a, 0x22]),
    (80.0, [0x5a, 0x46, 0x3a]),
    (90.0, [0x40, 0x32, 0x2a]),
    (100.0, [0x62, 0x4e, 0x42]),
    (110.0, [0x32, 0x28, 0x22]),
];

/// 通用着色：按 `mask × 强度` 与目标色混合，保留原图明暗。
pub(super) fn tint_with_range(
    img: &ImageF,
    mask: &[f32],
    colour: [f32; 3],
    strength: f32,
    keep_luma: f32,
    lmin: f32,
    lmax: f32,
) -> ImageF {
    let mut out = img.clone();
    for i in 0..img.w * img.h {
        let w = (mask[i] * strength).clamp(0.0, 1.0);
        if w <= 1e-4 {
            continue;
        }
        let a = img.get(i);
        let k = 1.0 - keep_luma + keep_luma * (luma(a) * 2.2).clamp(lmin, lmax);
        let t = [clamp01(colour[0] * k), clamp01(colour[1] * k), clamp01(colour[2] * k)];
        out.set(i, [
            clamp01(a[0] + (t[0] - a[0]) * w),
            clamp01(a[1] + (t[1] - a[1]) * w),
            clamp01(a[2] + (t[2] - a[2]) * w),
        ]);
    }
    out
}

fn apply_palette(img: &ImageF, mask: &[f32], table: &[(f32, [u8; 3])], choice: f32, degree: f32, gain: f32, keep_luma: f32) -> Option<ImageF> {
    let c = palette(choice, table)?;
    (degree > 0.0).then(|| tint_with_range(img, mask, c, gain * degree / 100.0, keep_luma, 0.15, 1.6))
}

pub fn apply_eyeshadow(img: &ImageF, mask: &[f32], choice: f32, degree: f32) -> Option<ImageF> {
    apply_palette(img, mask, EYESHADOW_COLOURS, choice, degree, 0.55, 0.5)
}
pub fn apply_eyeliner(img: &ImageF, mask: &[f32], choice: f32, degree: f32) -> Option<ImageF> {
    apply_palette(img, mask, EYELINER_COLOURS, choice, degree, 0.85, 0.2)
}
pub fn apply_eyelash(img: &ImageF, mask: &[f32], choice: f32, degree: f32) -> Option<ImageF> {
    apply_palette(img, mask, EYELASH_COLOURS, choice, degree, 0.8, 0.25)
}
pub fn apply_iris(img: &ImageF, mask: &[f32], choice: f32, degree: f32) -> Option<ImageF> {
    apply_palette(img, mask, IRIS_COLOURS, choice, degree, 0.7, 0.55)
}
pub fn apply_blush(img: &ImageF, mask: &[f32], choice: f32, degree: f32) -> Option<ImageF> {
    apply_palette(img, mask, BLUSH_COLOURS, choice, degree, 0.4, 0.6)
}
pub fn apply_brow(img: &ImageF, mask: &[f32], choice: f32, degree: f32) -> Option<ImageF> {
    apply_palette(img, mask, BROW_COLOURS, choice, degree, 0.6, 0.4)
}

pub(crate) fn apply_undereye_style(img: &ImageF, mask: &[f32], choice: f32, degree: f32) -> Option<ImageF> {
    if choice == 10.0 { return apply_undereye(img, mask, degree); }
    // Add a soft highlight while retaining local contrast and the tint of the
    // chosen swatch, including the cooler, less luminous contour styles.
    let tint = palette(choice, UNDEREYE_COLOURS)?;
    if degree <= 0.0 { return None; }
    let mut out = img.clone();
    for (i,&m) in mask.iter().enumerate() {
        if m <= 0.0001 { continue; }
        let src = img.get(i);
        let amount = (degree/100. * m).clamp(0.,1.);
        out.set(i,std::array::from_fn(|c| {
            let delta = 0.35*(tint[c]-src[c])+0.10*(1.-src[c]);
            clamp01(src[c]+amount*delta)
        }));
    }
    Some(out)
}

/// 卧蚕：提亮下眼睑，不改变色相。
pub fn apply_undereye(img: &ImageF, mask: &[f32], degree: f32) -> Option<ImageF> {
    if degree <= 0.0 {
        return None;
    }
    let mut out = img.clone();
    for i in 0..img.w * img.h {
        let w = (mask[i] * 0.45 * degree / 100.0).clamp(0.0, 1.0);
        if w <= 1e-4 {
            continue;
        }
        let a = img.get(i);
        out.set(i, [
            clamp01(a[0] + (1.0 - a[0]) * w * 0.35),
            clamp01(a[1] + (1.0 - a[1]) * w * 0.32),
            clamp01(a[2] + (1.0 - a[2]) * w * 0.30),
        ]);
    }
    Some(out)
}

/// 把一张妆容贴图按 `rect` 乘到图上（左/右眼、腮红共用），用 2D 积分图实现 O(1) 面积平均。
pub fn overlay_patch(img: &ImageF, patch: &ImageF, rect: [f32; 4], strength: f32) -> ImageF {
    let mut out = img.clone_par();
    overlay_patch_in_place(&mut out, patch, rect, strength);
    out
}

/// 原地叠加贴图（避免多余的整图复制）。
pub fn overlay_patch_in_place(out: &mut ImageF, patch: &ImageF, rect: [f32; 4], strength: f32) {
    let k = strength.clamp(0.0, 1.0);
    if k <= 0.0 || rect[2] < 2.0 || rect[3] < 2.0 || patch.w == 0 || patch.h == 0 || out.w == 0 || out.h == 0 {
        return;
    }
    let (w, h) = (out.w, out.h);
    let x0 = rect[0].floor() as isize;
    let y0 = rect[1].floor() as isize;
    let pw = rect[2].ceil() as isize;
    let ph = rect[3].ceil() as isize;
    let ty_start = y0.max(0).min(h as isize) as usize;
    let ty_end = (y0 + ph).max(0).min(h as isize) as usize;
    let tx_start = x0.max(0).min(w as isize) as usize;
    let tx_end = (x0 + pw).max(0).min(w as isize) as usize;
    if ty_start >= ty_end || tx_start >= tx_end {
        return;
    }

    // Build 2D prefix-sum (summed-area table) of `patch` for O(1) exact box average.
    let (sw, sh) = (patch.w, patch.h);
    let sw1 = sw + 1;
    let mut sat = vec![[0.0f64; 3]; (sh + 1) * sw1];
    for sy in 0..sh {
        let mut row_acc = [0.0f64; 3];
        let prev = sy * sw1;
        let cur = (sy + 1) * sw1;
        for sx in 0..sw {
            let p = patch.get(sy * sw + sx);
            row_acc[0] += p[0] as f64;
            row_acc[1] += p[1] as f64;
            row_acc[2] += p[2] as f64;
            let above = sat[prev + sx + 1];
            sat[cur + sx + 1] = [above[0] + row_acc[0], above[1] + row_acc[1], above[2] + row_acc[2]];
        }
    }

    let (rw, rh) = (sw as f32 / pw as f32, sh as f32 / ph as f32);
    let span = |i: isize, ratio: f32, src: usize| -> (usize, usize) {
        let a = ((i as f32 * ratio) as usize).min(src - 1);
        let mut b = (((i + 1) as f32 * ratio).ceil() as usize).min(src);
        if b <= a + 1 {
            b = (a + 2).min(src);
        }
        (a, b)
    };
    let x_spans: Vec<(usize, usize)> = (tx_start..tx_end).map(|tx| span(tx as isize - x0, rw, sw)).collect();

    out.data[ty_start * w * 3..ty_end * w * 3]
        .par_chunks_mut(w * 3)
        .enumerate()
        .for_each(|(dy, row)| {
            let ty = ty_start + dy;
            let (sy0, sy1) = span(ty as isize - y0, rh, sh);
            let (r0, r1) = (sy0 * sw1, sy1 * sw1);
            let dh = (sy1 - sy0) as f64;
            for (idx, &(sx0, sx1)) in x_spans.iter().enumerate() {
                let tx = tx_start + idx;
                let inv_n = 1.0 / (dh * (sx1 - sx0) as f64);
                let (a, b, c, d) = (sat[r1 + sx1], sat[r0 + sx1], sat[r1 + sx0], sat[r0 + sx0]);
                let p0 = ((a[0] - b[0] - c[0] + d[0]) * inv_n) as f32;
                let p1 = ((a[1] - b[1] - c[1] + d[1]) * inv_n) as f32;
                let p2 = ((a[2] - b[2] - c[2] + d[2]) * inv_n) as f32;
                let g0 = 1.0 - k * (1.0 - p0);
                let g1 = 1.0 - k * (1.0 - p1);
                let g2 = 1.0 - k * (1.0 - p2);
                if g0 >= 1.0 && g1 >= 1.0 && g2 >= 1.0 {
                    continue;
                }
                let o = tx * 3;
                row[o] = clamp01(row[o] * g0);
                row[o + 1] = clamp01(row[o + 1] * g1);
                row[o + 2] = clamp01(row[o + 2] * g2);
            }
        });
}

/// 按档位选贴图文件名：`choice` 10/20/… 对应 `…1/…2/…`。
/// 贴图不存在就返回 `None`（与原版一致）。
pub fn pick_patch(kind: &str, choice: f32, right: bool) -> Option<String> {
    let idx = (choice / 10.0).round() as i32;
    if idx <= 0 {
        return None;
    }
    let side = if right { "right" } else { "left" };
    let name = match kind {
        "eyemakeup" | "eyeliner" | "eyelash" | "pupil" | "undereye" => format!("{side}_{kind}{idx}.png"),
        "blush" => format!("blush{idx}.png"),
        _ => return None,
    };
    find_texture(&name).map(|_| name)
}

/// 是否安装过妆容贴图。具体档位仍需分别查找。
pub fn has_textures() -> bool {
    let has_png = |d: std::path::PathBuf| {
        std::fs::read_dir(d)
            .ok()
            .map(|rd| rd.flatten().any(|e| e.path().extension().and_then(|s| s.to_str()).map_or(false, |ext| ext.eq_ignore_ascii_case("png"))))
            .unwrap_or(false)
    };
    texture_dir().map(has_png).unwrap_or(false) || user_texture_dir().map(has_png).unwrap_or(false)
}

/// 用贴图做眼妆类效果：左右眼各贴一次。贴图缺失时返回 None（调用方决定是否退回着色近似）。
pub fn apply_eye_patch(img: &ImageF, lm: &[[f32; 2]], kind: &str, choice: f32, degree: f32) -> Option<ImageF> {
    if degree <= 0.0 {
        return None;
    }
    // Require the pair. A partial or corrupted installation should tint both
    // eyes with the same fallback, not leave one eye without makeup.
    let mut out: Option<ImageF> = None;
    for right in [false, true] {
        let name = pick_patch(kind, choice, right)?;
        let path = find_texture(&name)?;
        let tex = load_texture_cached(&path)?;
        let Some(rect) = eye_rect(lm, right, img.w, img.h) else { continue };
        let buf = out.get_or_insert_with(|| img.clone_par());
        overlay_patch_in_place(buf, &tex, rect, degree / 100.0);
    }
    out
}

/// 腮红贴图：一张素材里左右两颊都在，按两颊间距换算帧宽并贴一次。
pub fn apply_blush_patch(img: &ImageF, lm: &[[f32; 2]], choice: f32, degree: f32) -> Option<ImageF> {
    if degree <= 0.0 {
        return None;
    }
    let name = pick_patch("blush", choice, false)?;
    let path = find_texture(&name)?;
    let tex = load_texture_cached(&path)?;
    let (l, r) = (point(lm, 50, img.w, img.h), point(lm, 280, img.w, img.h));
    let fw = (r[0] - l[0]).abs().max(1.0) / 0.43;
    let fh = fw * 1.2;
    let rect = [l[0] - 0.28 * fw, (l[1] + r[1]) * 0.5 - 0.47 * fh, fw, fh];
    Some(overlay_patch(img, &tex, rect, degree / 100.0))
}
