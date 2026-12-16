//! 妆容与染发：人脸 / 唇 / 发 / 眼 / 眉 / 腮红 / 泪沟区域掩膜与几何辅助。

use crate::image::ImageF;
use crate::skin::{blur_plane, luma};

/// 唇部掩膜：在人脸下半部里找「比周围皮肤更红、更饱和」的像素。
pub fn lips_mask(img: &ImageF, face: [f32; 4]) -> Vec<f32> {
    let (w, h) = (img.w, img.h);
    let (fx, fy, fw, fh) = (
        face[0] * w as f32,
        face[1] * h as f32,
        face[2] * w as f32,
        face[3] * h as f32,
    );
    // 唇部大致在人脸框纵向 55%–90%、横向 20%–80%
    let (y0, y1) = ((fy + 0.55 * fh) as isize, (fy + 0.90 * fh) as isize);
    let (x0, x1) = ((fx + 0.20 * fw) as isize, (fx + 0.80 * fw) as isize);
    let inside = |x: usize, y: usize| {
        let (xi, yi) = (x as isize, y as isize);
        xi >= x0 && xi < x1 && yi >= y0 && yi < y1
    };

    // 该区域的皮肤红度基准（Cr 中位数）
    let mut vals: Vec<f32> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if !inside(x, y) {
                continue;
            }
            let p = img.get(y * w + x);
            let (r, g, b) = (p[0] * 255.0, p[1] * 255.0, p[2] * 255.0);
            vals.push(128.0 + 0.5 * r - 0.418688 * g - 0.081312 * b);
        }
    }
    if vals.len() < 64 {
        return vec![0.0; w * h];
    }
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = vals[vals.len() / 2];

    let mut raw = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            if !inside(x, y) {
                continue;
            }
            let p = img.get(y * w + x);
            let (r, g, b) = (p[0] * 255.0, p[1] * 255.0, p[2] * 255.0);
            let cr = 128.0 + 0.5 * r - 0.418688 * g - 0.081312 * b;
            // 比区域中位数更红就是唇
            raw[y * w + x] = smoothstep(3.0, 11.0, cr - median);
        }
    }
    blur_plane(&raw, w, h, (w.max(h) as f32 / 1200.0).max(1.0))
}

/// 头发掩膜：人脸框外的一圈里，暗且低饱和的像素。

/// 头发掩膜：人脸框外的一圈里，暗且低饱和的像素。
pub fn hair_mask(img: &ImageF, face: [f32; 4]) -> Vec<f32> {
    let (w, h) = (img.w, img.h);
    let (fx, fy, fw, fh) = (
        face[0] * w as f32,
        face[1] * h as f32,
        face[2] * w as f32,
        face[3] * h as f32,
    );
    let cx = fx + fw * 0.5;
    let cy = fy + fh * 0.45;
    let rx = fw * 1.45;
    let ry = fh * 1.15;

    let mut raw = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let dx = (x as f32 - cx) / rx.max(1.0);
            let dy = (y as f32 - cy) / ry.max(1.0);
            let d = dx * dx + dy * dy;
            // 只取人脸椭圆之外、外扩椭圆之内
            if d > 1.0 || d < 0.55 {
                continue;
            }
            let p = img.get(y * w + x);
            let l = luma(p);
            let top = p[0].max(p[1]).max(p[2]);
            let sat = if top > 1e-3 {
                (top - p[0].min(p[1]).min(p[2])) / top
            } else {
                0.0
            };
            // 头发：暗 + 低饱和
            let dark = 1.0 - smoothstep(0.16, 0.34, l);
            let low_sat = 1.0 - smoothstep(0.18, 0.42, sat);
            raw[y * w + x] = dark * low_sat;
        }
    }
    blur_plane(&raw, w, h, (w.max(h) as f32 / 1500.0).max(1.0))
}

/// 把 `tint` 按 `mask × 强度` 混到图上（与原版最终合成一致：`(1-w)·原 + w·染后`）。

pub(super) fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    if b <= a {
        return if x >= b { 1.0 } else { 0.0 };
    }
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// ---------------------------------------------------------------------------
// 以下掩膜来自人脸网格（478 点），点位索引与 MediaPipe FaceMesh 一致。
// ---------------------------------------------------------------------------

/// 外唇轮廓。

/// 外唇轮廓。
pub const LIPS_OUTER: &[usize] = &[
    61, 146, 91, 181, 84, 17, 314, 405, 321, 375, 291, 409, 270, 269, 267, 0, 37, 39, 40, 185,
];
/// 内唇轮廓（张口时用来挖掉牙齿）。

/// 内唇轮廓（张口时用来挖掉牙齿）。
pub const LIPS_INNER: &[usize] = &[
    78, 95, 88, 178, 87, 14, 317, 402, 318, 324, 308, 415, 310, 311, 312, 13, 82, 81, 80, 191,
];
/// 左眼轮廓。

/// 左眼轮廓。
pub const EYE_LEFT: &[usize] = &[33, 7, 163, 144, 145, 153, 154, 155, 133, 173, 157, 158, 159, 160, 161, 246];
/// 右眼轮廓。

/// 右眼轮廓。
pub const EYE_RIGHT: &[usize] = &[263, 249, 390, 373, 374, 380, 381, 382, 362, 398, 384, 385, 386, 387, 388, 466];
/// 左眉。

/// 左眉。
pub const BROW_LEFT: &[usize] = &[70, 63, 105, 66, 107, 55, 65, 52, 53, 46];
/// 右眉。

/// 右眉。
pub const BROW_RIGHT: &[usize] = &[300, 293, 334, 296, 336, 285, 295, 283, 282, 276];
/// 脸缘（用来把脸排除在头发区域之外）。

/// 脸缘（用来把脸排除在头发区域之外）。
pub const FACE_OVAL: &[usize] = &[
    10, 338, 297, 332, 284, 251, 389, 356, 454, 323, 361, 288, 397, 365, 379, 378, 400, 377, 152,
    148, 176, 149, 150, 136, 172, 58, 132, 93, 234, 127, 162, 21, 54, 103, 67, 109,
];

/// 多边形填充成 0..1 的掩膜（奇偶规则扫描线），再按半径羽化。

/// 多边形填充成 0..1 的掩膜（奇偶规则扫描线），再按半径羽化。
pub(crate) fn polygon_mask(w: usize, h: usize, points: &[[f32; 2]], radius: f32) -> Vec<f32> {
    let mut raw = vec![0f32; w * h];
    if points.len() < 3 {
        return raw;
    }
    let ys: Vec<f32> = points.iter().map(|p| p[1]).collect();
    let (top, bottom) = (
        ys.iter().cloned().fold(f32::INFINITY, f32::min),
        ys.iter().cloned().fold(f32::NEG_INFINITY, f32::max),
    );
    let y0 = (top.max(0.0) as usize).min(h.saturating_sub(1));
    let y1 = (bottom.ceil().max(0.0) as usize).min(h.saturating_sub(1));
    for y in y0..=y1 {
        let sy = y as f32 + 0.5;
        let mut xs: Vec<f32> = Vec::new();
        for i in 0..points.len() {
            let a = points[i];
            let b = points[(i + 1) % points.len()];
            if (a[1] <= sy && b[1] > sy) || (b[1] <= sy && a[1] > sy) {
                let t = (sy - a[1]) / (b[1] - a[1]);
                xs.push(a[0] + t * (b[0] - a[0]));
            }
        }
        xs.sort_by(|p, q| p.partial_cmp(q).unwrap_or(std::cmp::Ordering::Equal));
        for pair in xs.chunks_exact(2) {
            if pair[1] < 0.0 || pair[0] >= w as f32 {
                continue;
            }
            let (xa, xb) = (pair[0].max(0.0), pair[1].min((w - 1) as f32));
            let x0 = xa.ceil() as usize;
            let x1 = xb.floor() as usize;
            if x0 <= x1 && x1 < w {
                for x in x0..=x1 {
                    raw[y * w + x] = 1.0;
                }
            }
        }
    }
    if radius > 0.0 {
        blur_plane(&raw, w, h, radius)
    } else {
        raw
    }
}

pub(super) fn pick(lm: &[[f32; 2]], idx: &[usize], w: usize, h: usize) -> Vec<[f32; 2]> {
    idx.iter()
        .filter_map(|&i| lm.get(i))
        .map(|p| [p[0] * w as f32, p[1] * h as f32])
        .collect()
}

pub(super) fn unit(w: usize, h: usize) -> f32 {
    (w.max(h) as f32 / 3000.0).max(0.05)
}

/// 由网格点得到唇部掩膜（外唇减去内唇，羽化）。

/// 由网格点得到唇部掩膜（外唇减去内唇，羽化）。
pub fn lips_mask_from(lm: &[[f32; 2]], w: usize, h: usize) -> Vec<f32> {
    let r = (1.5 * unit(w, h)).max(1.0);
    let outer = polygon_mask(w, h, &pick(lm, LIPS_OUTER, w, h), r);
    let inner = polygon_mask(w, h, &pick(lm, LIPS_INNER, w, h), r);
    outer.iter().zip(&inner).map(|(a, b)| (a - b).max(0.0)).collect()
}

/// 由网格点得到头发掩膜：脸缘外扩一圈、**且确实是暗的低饱和像素**，并扣掉脸本身。

/// 由网格点得到头发掩膜：脸缘外扩一圈、**且确实是暗的低饱和像素**，并扣掉脸本身。
pub fn hair_mask_from(lm: &[[f32; 2]], img: &ImageF, w: usize, h: usize) -> Vec<f32> {
    let oval = pick(lm, FACE_OVAL, w, h);
    if oval.len() < 8 {
        return vec![0.0; w * h];
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in &oval {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    let (rx, ry) = ((x1 - x0) * 0.62, (y1 - y0) * 0.62);
    let face = polygon_mask(w, h, &oval, (2.0 * unit(w, h)).max(1.0));

    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let dx = (x as f32 - cx) / rx.max(1.0);
            let dy = (y as f32 - cy) / ry.max(1.0);
            if dx * dx + dy * dy > 1.0 {
                continue;
            }
            let i = y * w + x;
            if face[i] > 0.5 {
                continue;
            }
            let p = img.get(i);
            let top = p[0].max(p[1]).max(p[2]);
            let sat = if top > 1e-3 { (top - p[0].min(p[1]).min(p[2])) / top } else { 0.0 };
            let dark = 1.0 - smoothstep(0.16, 0.34, luma(p));
            let low_sat = 1.0 - smoothstep(0.18, 0.42, sat);
            out[i] = dark * low_sat;
        }
    }
    blur_plane(&out, w, h, (2.5 * unit(w, h)).max(1.0))
}

/// 由网格点位取一侧眼的矩形：返回 `(x, y, w, h)`（像素）。

/// 由网格点位取一侧眼的矩形：返回 `(x, y, w, h)`（像素）。
pub(super) fn eye_rect(lm: &[[f32; 2]], right: bool, w: usize, h: usize) -> Option<[f32; 4]> {
    // 原版 `FUN_1800a05e0` 里每只眼用的 6 个点（二进制常量读出）：
    // 左 = 153,144,33,160,158,133；右 = 373,380,362,385,387,263
    let idx: &[usize] = if right {
        &[373, 380, 362, 385, 387, 263]
    } else {
        &[153, 144, 33, 160, 158, 133]
    };
    let pts: Vec<[f32; 2]> = idx
        .iter()
        .filter_map(|&i| lm.get(i))
        .map(|p| [p[0] * w as f32, p[1] * h as f32])
        .collect();
    if pts.len() < 4 {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in &pts {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    let bw = (x1 - x0).max(4.0);
    // 素材 409×300，眼中心落在帧内 (0.477, 0.50)：把该点对齐到真实眼中心。
    //
    // 宽度系数是**实测**的：原版眼影/眼线/卧蚕的改动像素分别是 15 547 / 1 772 / 2 881，
    // 本实现取 2.4 倍眼宽时为 15 661 / 1 778 / 2 908（差 0.7%、0.3%、0.9%）；
    // 旧默认 1.6 只有原版覆盖面的 44%。LUMAISLE_EYE_W 仍可覆盖。
    let wf: f32 = std::env::var("LUMAISLE_EYE_W").ok().and_then(|v| v.parse().ok()).unwrap_or(2.4);
    let tw = bw * wf;
    // 高度系数同样可覆盖：素材是 409×300，但原版把贴图铺到的 ROI 未必同比例。
    let hf: f32 = std::env::var("LUMAISLE_EYE_H").ok().and_then(|v| v.parse().ok()).unwrap_or(300.0 / 409.0);
    let th = tw * hf;
    Some([cx - 0.477 * tw, cy - 0.50 * th, tw, th])
}

/// 妆容贴图目录。

/// 椭圆掩膜（中心、半径以像素计）。
pub(super) fn ellipse_mask(w: usize, h: usize, c: [f32; 2], r: [f32; 2], blur: f32) -> Vec<f32> {
    let mut raw = vec![0.0f32; w * h];
    let (x0, x1) = ((c[0] - r[0]).max(0.0) as usize, ((c[0] + r[0]) as usize).min(w));
    let (y0, y1) = ((c[1] - r[1]).max(0.0) as usize, ((c[1] + r[1]) as usize).min(h));
    for y in y0..y1 {
        for x in x0..x1 {
            let dx = (x as f32 - c[0]) / r[0].max(1.0);
            let dy = (y as f32 - c[1]) / r[1].max(1.0);
            let d = (dx * dx + dy * dy).sqrt();
            if d < 1.0 {
                raw[y * w + x] = (1.0 - d).powi(2);
            }
        }
    }
    if blur > 0.0 { blur_plane(&raw, w, h, blur) } else { raw }
}

pub(super) fn point(lm: &[[f32; 2]], i: usize, w: usize, h: usize) -> [f32; 2] {
    match lm.get(i) {
        Some(p) => [p[0] * w as f32, p[1] * h as f32],
        None => [0.0, 0.0],
    }
}

/// 沿折线画一条有宽度的带（眼线、睫毛），用精确点到线段距离平方（无 sqrt、无重复盖章）。
pub(crate) fn stroke_mask(w: usize, h: usize, pts: &[[f32; 2]], width: f32, blur: f32) -> Vec<f32> {
    let mut raw = vec![0.0f32; w * h];
    if w == 0 || h == 0 {
        return raw;
    }
    let r = width.max(0.5);
    let (r2, inv_r2) = (r * r, 1.0 / (r * r));
    for pair in pts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
        let ab2 = abx * abx + aby * aby;
        let inv_ab2 = if ab2 > 1e-6 { 1.0 / ab2 } else { 0.0 };
        let x0 = (a[0].min(b[0]) - r).floor().max(0.0) as usize;
        let x1 = ((a[0].max(b[0]) + r).ceil().max(0.0) as usize).min(w.saturating_sub(1));
        let y0 = (a[1].min(b[1]) - r).floor().max(0.0) as usize;
        let y1 = ((a[1].max(b[1]) + r).ceil().max(0.0) as usize).min(h.saturating_sub(1));
        if x0 > x1 || y0 > y1 {
            continue;
        }
        for y in y0..=y1 {
            let py = y as f32 - a[1];
            let row = y * w;
            for x in x0..=x1 {
                let px = x as f32 - a[0];
                let t = if inv_ab2 > 0.0 { ((px * abx + py * aby) * inv_ab2).clamp(0.0, 1.0) } else { 0.0 };
                let dx = px - t * abx;
                let dy = py - t * aby;
                let d2 = dx * dx + dy * dy;
                if d2 < r2 {
                    let v = 1.0 - d2 * inv_r2;
                    let idx = row + x;
                    if v > raw[idx] {
                        raw[idx] = v;
                    }
                }
            }
        }
    }
    if blur > 0.0 { blur_plane(&raw, w, h, blur) } else { raw }
}

/// 上眼睑折线（眼线与睫毛用）。

/// 上眼睑折线（眼线与睫毛用）。
pub(super) fn upper_lid(lm: &[[f32; 2]], right: bool, w: usize, h: usize) -> Vec<[f32; 2]> {
    let idx: &[usize] = if right {
        &[263, 466, 388, 387, 386, 385, 384, 398, 362]
    } else {
        &[33, 246, 161, 160, 159, 158, 157, 173, 133]
    };
    idx.iter().map(|&i| point(lm, i, w, h)).collect()
}

/// 下眼睑折线（卧蚕用）。

/// 下眼睑折线（卧蚕用）。
pub(super) fn lower_lid(lm: &[[f32; 2]], right: bool, w: usize, h: usize) -> Vec<[f32; 2]> {
    let idx: &[usize] = if right {
        &[263, 249, 390, 373, 374, 380, 381, 382, 362]
    } else {
        &[33, 7, 163, 144, 145, 153, 154, 155, 133]
    };
    idx.iter().map(|&i| point(lm, i, w, h)).collect()
}

/// 眼影掩膜：上眼睑之上的一片，扣掉眼球本身。

/// 眼影掩膜：上眼睑之上的一片，扣掉眼球本身。
pub fn eyeshadow_mask_from(lm: &[[f32; 2]], w: usize, h: usize) -> Vec<f32> {
    let u = unit(w, h);
    let eyes = eyes_mask_from(lm, w, h);
    let mut out = vec![0.0f32; w * h];
    let shift = (7.0 * u).max(3.0);
    let mut band = Vec::new();
    for right in [false, true] {
        let lid = upper_lid(lm, right, w, h);
        let top: Vec<[f32; 2]> = lid.iter().map(|p| [p[0], p[1] - shift]).collect();
        let mut poly = lid.clone();
        poly.extend(top.into_iter().rev());
        band.push(polygon_mask(w, h, &poly, (2.0 * u).max(1.0)));
    }
    for i in 0..w * h {
        out[i] = (band[0][i].max(band[1][i]) * (1.0 - eyes[i])).clamp(0.0, 1.0);
    }
    out
}

fn max_pair(a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b).map(|(x, y)| x.max(*y)).collect()
}

/// 眼线掩膜（上眼睑一条细带）。
pub fn eyeliner_mask_from(lm: &[[f32; 2]], w: usize, h: usize) -> Vec<f32> {
    let u = unit(w, h);
    max_pair(
        &stroke_mask(w, h, &upper_lid(lm, false, w, h), (1.2 * u).max(0.8), u),
        &stroke_mask(w, h, &upper_lid(lm, true, w, h), (1.2 * u).max(0.8), u),
    )
}

/// 睫毛掩膜（比眼线更宽，贴着眼睑）。
pub fn eyelash_mask_from(lm: &[[f32; 2]], w: usize, h: usize) -> Vec<f32> {
    let u = unit(w, h);
    max_pair(
        &stroke_mask(w, h, &upper_lid(lm, false, w, h), (1.8 * u).max(1.1), u * 1.5),
        &stroke_mask(w, h, &upper_lid(lm, true, w, h), (1.8 * u).max(1.1), u * 1.5),
    )
}

/// 卧蚕掩膜（下眼睑下方一条带）。
pub fn undereye_mask_from(lm: &[[f32; 2]], w: usize, h: usize) -> Vec<f32> {
    let mut mask = vec![0f32; w*h];
    let top = point(lm,10,w,h);
    let chin = point(lm,152,w,h);
    let (dx,dy) = (chin[0]-top[0],chin[1]-top[1]);
    let height = dx.hypot(dy);
    if height<1. { return mask; }
    for right in [false,true] {
        let mut lid=lower_lid(lm,right,w,h);
        let span=(lid[8][0]-lid[0][0]).hypot(lid[8][1]-lid[0][1]);
        if span<3. { continue; }
        let shift=(0.13*span).max(1.)/height;
        for p in &mut lid { p[0]+=shift*dx; p[1]+=shift*dy; }
        let band=stroke_mask(w,h,&lid[1..8],(0.095*span).max(1.),(0.04*span).max(0.5));
        for (a,b) in mask.iter_mut().zip(band) { *a=a.max(b); }
    }
    mask
}

/// Cosmetic lenses colour the exposed iris ring only. Leave the pupil,
/// eyelids and sclera unchanged, including when the eyes are partly closed.
pub(crate) fn iris_tint_mask(lm:&[[f32;2]],w:usize,h:usize) -> Vec<f32> {
    use crate::color::smoothstep;
    if lm.len()<478 { return vec![0.;w*h]; }
    let mut mask=eyes_mask_from(lm,w,h);
    let rings=[468,473].map(|id| {
        let [x,y]=point(lm,id,w,h);
        let radius=(id+1..=id+4).map(|edge| {
            let [a,b]=point(lm,edge,w,h);
            (a-x).hypot(b-y)
        }).sum::<f32>()*0.25;
        (x,y,radius)
    });
    for (i,m) in mask.iter_mut().enumerate() {
        if *m<=0.5 { *m=0.; continue; }
        let mut ring=0f32;
        for (x,y,r) in rings {
            if r<1. {continue;}
            let d=(x-(i%w) as f32).hypot(y-(i/w) as f32)/r;
            ring=ring.max(smoothstep(0.22,0.50,d)*(1.-smoothstep(0.85,1.04,d)));
        }
        *m=smoothstep(0.5,0.9,*m)*ring;
    }
    mask
}

/// 瞳孔（虹膜）掩膜：468/473 是左右虹膜中心（478 点模型才有）。

/// 瞳孔（虹膜）掩膜：468/473 是左右虹膜中心（478 点模型才有）。
pub fn iris_mask_from(lm: &[[f32; 2]], w: usize, h: usize) -> Vec<f32> {
    let u = unit(w, h);
    if lm.len() < 475 {
        return vec![0.0; w * h];
    }
    let mut out = vec![0.0f32; w * h];
    for (c, edge) in [(468usize, 469usize), (473, 474)] {
        let centre = point(lm, c, w, h);
        let e = point(lm, edge, w, h);
        let r = ((e[0] - centre[0]).powi(2) + (e[1] - centre[1]).powi(2)).sqrt() * 1.6;
        let m = ellipse_mask(w, h, centre, [r.max(2.0 * u), r.max(2.0 * u)], u);
        for i in 0..w * h {
            if m[i] > out[i] { out[i] = m[i]; }
        }
    }
    out
}

/// 腮红区域：面颊点附近两团。

/// 腮红区域：面颊点附近两团。
pub fn blush_mask_from(lm: &[[f32; 2]], w: usize, h: usize) -> Vec<f32> {
    let u = unit(w, h);
    let mut out = vec![0.0f32; w * h];
    for (idx, dx) in [(50usize, -1.0f32), (280usize, 1.0)] {
        let p = point(lm, idx, w, h);
        let c = [p[0] + dx * 8.0 * u, p[1] + 6.0 * u];
        let m = ellipse_mask(w, h, c, [(26.0 * u).max(6.0), (18.0 * u).max(6.0)], 6.0 * u);
        for i in 0..w * h {
            if m[i] > out[i] { out[i] = m[i]; }
        }
    }
    out
}

/// 眉毛掩膜。
pub fn brows_mask_from(lm: &[[f32; 2]], w: usize, h: usize) -> Vec<f32> {
    let r = (4.0 * unit(w, h)).max(1.5);
    max_pair(&polygon_mask(w, h, &pick(lm, BROW_LEFT, w, h), r), &polygon_mask(w, h, &pick(lm, BROW_RIGHT, w, h), r))
}

/// 眉毛掩膜的别名（engine 里用的名字）。
pub fn brows_mask_soft_from(lm: &[[f32; 2]], w: usize, h: usize) -> Vec<f32> {
    brows_mask_from(lm, w, h)
}

/// 两只眼的轮廓并集。
pub fn eyes_mask_from(lm: &[[f32; 2]], w: usize, h: usize) -> Vec<f32> {
    let r = (1.0 * unit(w, h)).max(1.0);
    max_pair(&polygon_mask(w, h, &pick(lm, EYE_LEFT, w, h), r), &polygon_mask(w, h, &pick(lm, EYE_RIGHT, w, h), r))
}

// ---- 各项上色：颜色按预设名给出（10=第一档，依次 10 递增） ----
