//! 祛除瑕疵 (group 1): spots and wrinkles, approximated.
//!
//! The original removes blemishes with generative models of its own. Here a spot is something
//! small that stands out from its surroundings and a wrinkle a thin line that is a little
//! darker: both are replaced by the local median, the more so the more they stand out. What
//! stands out is labelled on a small copy of the image and only components that are small
//! (spots) or thin (lines) are touched, so lips, eyes and brows stay as they are. Everything
//! stays inside the skin mask.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    color::smoothstep,
    image::{clamp01, ImageF},
    params::Params,
    skin::{luma, skin_mask},
};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Blemish {
    /// 祛斑祛痘 0..100 = 0: the switch of the three below
    pub acne: f32,
    /// 祛斑 0..100 = 100
    pub freckles: f32,
    /// 祛痘 0..100 = 100
    pub pimples: f32,
    /// 质感 0..100 = 100 (legacy wire name Remove_moles)
    pub moles: f32,
    /// 祛抬头纹、祛川字纹、祛眼周纹、祛法令纹、祛脸颊纹、祛木偶纹, each 0..100 = 0
    pub wrinkles: [f32; 6],
}

impl Default for Blemish {
    fn default() -> Self {
        Self { acne: 0.0, freckles: 100.0, pimples: 100.0, moles: 100.0, wrinkles: [0.0; 6] }
    }
}

/// (parameter name, label, slider, starts an effect), in the order of the original. Every
/// slider runs 0..100.
pub const SLIDERS: &[(&str, &str, fn(&mut Blemish) -> &mut f32, bool)] = &[
    ("Remove_freckles_and_acne", "祛斑祛痘", |b| &mut b.acne, true),
    ("Remove_freckles", "祛斑", |b| &mut b.freckles, false),
    ("Remove_acne", "祛痘", |b| &mut b.pimples, false),
    ("Remove_moles", "质感", |b| &mut b.moles, false),
    ("reduce_forehead_wrinkles", "祛抬头纹", |b| &mut b.wrinkles[0], true),
    ("reduce_glabellar_wrinkles", "祛川字纹", |b| &mut b.wrinkles[1], true),
    ("reduce_periorbital_wrinkles", "祛眼周纹", |b| &mut b.wrinkles[2], true),
    ("reduce_nasolabial_folds", "祛法令纹", |b| &mut b.wrinkles[3], true),
    ("reduce_cheek_wrinkles", "祛脸颊纹", |b| &mut b.wrinkles[4], true),
    ("reduce_marionette_lines", "祛木偶纹", |b| &mut b.wrinkles[5], true),
];

impl Blemish {
    pub fn from_params(params: &Params) -> Blemish {
        let mut b = Blemish::default();
        for (name, _, field, _) in SLIDERS {
            if let Some(value) = params.other.get(*name).and_then(Value::as_f64) {
                *field(&mut b) = value as f32;
            }
        }
        b
    }

    fn lines(&self) -> f32 {
        self.wrinkles.iter().copied().fold(0.0f32, f32::max) / 100.0
    }

    fn spots(&self) -> f32 {
        if self.freckles <= 0. && self.pimples <= 0. && self.moles <= 0. { return 0.; }
        clamp01(self.acne / 100.)
    }

    fn spot_response(&self, c: [f32;3], nearby: [f32;3], darker: f32) -> f32 {
        // A red excess relative to the surrounding skin is more useful than
        // absolute redness. Low-contrast texture gets its own response.
        let excess = (c[0] - c[1]) - (nearby[0] - nearby[1]);
        let red = smoothstep(0.025, 0.105, excess);
        let dark = smoothstep(0.04, 0.14, darker);
        let texture = clamp01(self.moles * 0.01);
        let pigment = texture + dark * (clamp01(self.freckles * 0.01) - texture);
        pigment + red * (clamp01(self.pimples * 0.01) - pigment)
    }

    pub fn is_identity(&self) -> bool {
        self.spots() <= 0.0 && self.lines() <= 0.0
    }
}

/// Per-channel O(1)-sliding-histogram median over a square window of half width r (edges clamped).
/// Replaces O(N·R²) per-pixel heap allocations with Huang's 256-bin sliding histogram per row.
fn median_rgb(img: &ImageF, r: usize) -> ImageF {
    let (w, h) = (img.w, img.h);
    if w == 0 || h == 0 || r == 0 {
        return img.clone();
    }
    let n = w * h;
    let mut planes = [vec![0u8; n], vec![0u8; n], vec![0u8; n]];
    for (i, px) in img.data.chunks_exact(3).enumerate() {
        planes[0][i] = (clamp01(px[0]) * 255.0 + 0.5) as u8;
        planes[1][i] = (clamp01(px[1]) * 255.0 + 0.5) as u8;
        planes[2][i] = (clamp01(px[2]) * 255.0 + 0.5) as u8;
    }
    let win_half = ((2 * r + 1) * (2 * r + 1)) / 2;
    let r_i = r as isize;
    let (w_max, h_max) = ((w - 1) as isize, (h - 1) as isize);
    const INV_255: f32 = 1.0 / 255.0;
    let mut out = ImageF::new(w, h);
    out.par_rows_mut().enumerate().for_each(|(y, row)| {
        let mut hists = [[0u32; 256]; 3];
        // Precompute clamped row base indices for dy in -r..=r
        let y_rows: Vec<usize> = (-r_i..=r_i)
            .map(|dy| (y as isize + dy).clamp(0, h_max) as usize * w)
            .collect();
        // Seed initial window at x = 0: left border x=0 has weight (r+1), plus dx=1..=r
        let left_w = (r + 1) as u32;
        for ch in 0..3 {
            let p = &planes[ch];
            let hist = &mut hists[ch];
            for &ry in &y_rows {
                hist[p[ry] as usize] += left_w;
                for dx in 1..=r {
                    hist[p[ry + dx.min(w - 1)] as usize] += 1;
                }
            }
        }
        // Track running median bin and count of elements strictly below median for O(1) update.
        let mut med = [0usize; 3];
        let mut below = [0u32; 3];
        for ch in 0..3 {
            let mut acc = 0u32;
            for b in 0..256 {
                let c = hists[ch][b];
                if acc + c > win_half as u32 {
                    med[ch] = b;
                    below[ch] = acc;
                    break;
                }
                acc += c;
            }
        }
        for (x, o) in row.chunks_exact_mut(3).enumerate() {
            for ch in 0..3 {
                o[ch] = med[ch] as f32 * INV_255;
            }
            if x + 1 < w {
                let sub_x = (x as isize - r_i).clamp(0, w_max) as usize;
                let add_x = (x as isize + r_i + 1).clamp(0, w_max) as usize;
                for ch in 0..3 {
                    let p = &planes[ch];
                    let hist = &mut hists[ch];
                    let mut m = med[ch];
                    let mut b_cnt = below[ch];
                    for &ry in &y_rows {
                        let old_v = p[ry + sub_x] as usize;
                        let new_v = p[ry + add_x] as usize;
                        if old_v != new_v {
                            hist[old_v] -= 1;
                            hist[new_v] += 1;
                            if old_v < m {
                                b_cnt -= 1;
                            }
                            if new_v < m {
                                b_cnt += 1;
                            }
                        }
                    }
                    // Rebalance median pointer (typically 0..2 steps)
                    while b_cnt > win_half as u32 {
                        m -= 1;
                        b_cnt -= hist[m];
                    }
                    while b_cnt + hist[m] <= win_half as u32 {
                        b_cnt += hist[m];
                        m += 1;
                    }
                    med[ch] = m;
                    below[ch] = b_cnt;
                }
            }
        }
    });
    out
}

/// Bilinear sample of a small 1-channel plane at normalized grid coords.
#[inline(always)]
fn sample_plane_bilin(plane: &[f32], sw: usize, sh: usize, fx: f32, fy: f32) -> f32 {
    let x0 = (fx as usize).min(sw - 1);
    let y0 = (fy as usize).min(sh - 1);
    let x1 = (x0 + 1).min(sw - 1);
    let y1 = (y0 + 1).min(sh - 1);
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let r0 = y0 * sw;
    let r1 = y1 * sw;
    let t = plane[r0 + x0] + (plane[r0 + x1] - plane[r0 + x0]) * tx;
    let b = plane[r1 + x0] + (plane[r1 + x1] - plane[r1 + x0]) * tx;
    t + (b - t) * ty
}

#[inline(always)]
fn sample_img_bilin(img: &ImageF, fx: f32, fy: f32) -> [f32; 3] {
    let (sw, sh) = (img.w, img.h);
    let x0 = (fx as usize).min(sw - 1);
    let y0 = (fy as usize).min(sh - 1);
    let x1 = (x0 + 1).min(sw - 1);
    let y1 = (y0 + 1).min(sh - 1);
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let d = &img.data;
    let (p00, p10) = ((y0 * sw + x0) * 3, (y0 * sw + x1) * 3);
    let (p01, p11) = ((y1 * sw + x0) * 3, (y1 * sw + x1) * 3);
    let mut out = [0.0f32; 3];
    for c in 0..3 {
        let t = d[p00 + c] + (d[p10 + c] - d[p00 + c]) * tx;
        let b = d[p01 + c] + (d[p11 + c] - d[p01 + c]) * tx;
        out[c] = t + (b - t) * ty;
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Component {
    min_x: usize,
    max_x: usize,
    min_y: usize,
    max_y: usize,
    area: usize,
}

impl Component {
    fn width(&self) -> usize {
        self.max_x - self.min_x + 1
    }
    fn height(&self) -> usize {
        self.max_y - self.min_y + 1
    }
    fn longest(&self) -> usize {
        self.width().max(self.height())
    }
    /// Mean thickness: a line has a small one whatever its length.
    fn thickness(&self) -> f32 {
        self.area as f32 / self.longest() as f32
    }
}

/// Labels the marked pixels, joining neighbours in all eight directions. Returns the label of
/// every pixel (0 for unmarked) and one record per label.
fn components(marks: &[bool], w: usize, h: usize) -> (Vec<u32>, Vec<Component>) {
    let mut labels = vec![0u32; w * h];
    let mut found: Vec<Component> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for start in 0..w * h {
        if !marks[start] || labels[start] != 0 {
            continue;
        }
        let id = found.len() as u32 + 1;
        let mut c = Component { min_x: w, max_x: 0, min_y: h, max_y: 0, area: 0 };
        labels[start] = id;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            c.area += 1;
            c.min_x = c.min_x.min(x);
            c.max_x = c.max_x.max(x);
            c.min_y = c.min_y.min(y);
            c.max_y = c.max_y.max(y);
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if marks[j] && labels[j] == 0 {
                        labels[j] = id;
                        stack.push(j);
                    }
                }
            }
        }
        found.push(c);
    }
    (labels, found)
}

/// 区域色调归一里单个像素的改动上限（0..1）：原版黑眼圈的 max 是 6–19 级（0.024–0.075）。
const MAX_STEP: f32 = 0.075;

/// 区域色调归一（黑眼圈 / 额头纹 / 法令纹这些 `reduce_*` 项）：把像素拉向周围的局部色调。
///
/// 原版实测就是“压局部对比度”而不是单向提亮：native 的 delta 与
/// 「像素亮度 − 局部均值」的相关系数是 −0.56…−0.85（023a22 −0.61、a10987 −0.56、
/// 0465d6 −0.56、13f79f 法令纹 −0.65），既有被提亮的暗斑也有被压暗的亮斑。
///
/// `mask` 是 0..1 的区域（眼下 / 额带），`strength` 0..1（= 滑杆 / 100）。
pub fn tone_flatten(img: &ImageF, mask: &[f32], strength: f32) -> Option<ImageF> {
    if strength <= 0.0 {
        return None;
    }
    let long = img.w.max(img.h) as f32;
    // 局部色调的尺度：长边的 2.2%（黑眼圈带 ≈ 30 px @1440）
    let local = crate::image::gaussian(img, (0.022 * long).max(1.5));
    let mut out = img.clone();
    let mut any = false;
    for i in 0..img.w * img.h {
        let w = mask[i].clamp(0.0, 1.0) * strength;
        if w <= 1e-3 {
            continue;
        }
        let c = img.get(i);
        let l = local.get(i);
        // 单像素上限：不封顶时睫毛/双眼皮的高反差边会被拉出几十级的台阶
        let step = |ch: usize| (l[ch] - c[ch]).clamp(-MAX_STEP, MAX_STEP) * w;
        out.set(i, [clamp01(c[0] + step(0)), clamp01(c[1] + step(1)), clamp01(c[2] + step(2))]);
        any = true;
    }
    any.then_some(out)
}

pub fn apply(img: &ImageF, b: &Blemish) -> Option<ImageF> {
    apply_with_mask(img, b, None)
}

/// 同上，但皱纹只作用在 `face`（seg_zw 概率图，整图尺度）高的地方；
/// 传 None 时退化为纯几何线检测（旧行为）。
pub fn apply_with_mask(img: &ImageF, b: &Blemish, face: Option<&[f32]>) -> Option<ImageF> {
    let (spots, lines) = (b.spots(), b.lines());
    if spots <= 0.0 && lines <= 0.0 {
        return None;
    }
    let (w, h) = (img.w, img.h);
    let unit = (w.max(h) as f32 / 3000.0).max(0.05);

    // Run full-res skin mask in parallel with small-scale median + connected components.
    let (mask, (near_small, far_small, gate_spot_s, gate_line_s, sw, sh)) = rayon::join(
        || skin_mask(img, unit),
        || {
            let small = img.fit_within(500);
            let (sw, sh) = (small.w, small.h);
            let k: f32 = (sw.max(sh) as f32 / 500.0).max(0.25);
            let (near_small, far_small) = rayon::join(
                || median_rgb(&small, (6.0 * k).round().max(1.0) as usize),
                || median_rgb(&small, (11.0 * k).round().max(2.0) as usize),
            );
            let marks: Vec<bool> = (0..sw * sh)
                .map(|i| {
                    let (c, n, f) = (small.get(i), near_small.get(i), far_small.get(i));
                    let deviates = (0..3).fold(0.0f32, |v, ch| v.max((c[ch] - n[ch]).abs()));
                    let darker = luma(f) - luma(c);
                    darker < 0.45 && (deviates > 0.05 || darker > 0.03)
                })
                .collect();
            let (labels, found) = components(&marks, sw, sh);
            let as_spot: Vec<bool> = found.iter().map(|c| c.longest() as f32 <= 0.05 * sh as f32).collect();
            let as_line: Vec<bool> = found
                .iter()
                .enumerate()
                .map(|(k, c)| as_spot[k] || c.thickness() <= 0.03 * sh as f32)
                .collect();
            let mut gate_spot = vec![0.0f32; sw * sh];
            let mut gate_line = vec![0.0f32; sw * sh];
            for i in 0..sw * sh {
                if labels[i] == 0 {
                    continue;
                }
                let c = labels[i] as usize - 1;
                gate_spot[i] = if as_spot[c] { 1.0 } else { 0.0 };
                gate_line[i] = if as_line[c] { 1.0 } else { 0.0 };
            }
            (near_small, far_small, gate_spot, gate_line, sw, sh)
        },
    );

    // Sample near/far/gates inline via bilinear interpolation ONLY on skin pixels (saves 192 MB of full-res upscales).
    let sx_scale = sw as f32 / w.max(1) as f32;
    let sy_scale = sh as f32 / h.max(1) as f32;
    let x_coords: Vec<f32> = (0..w).map(|x| ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, (sw - 1) as f32)).collect();

    let mut out = img.clone_par();
    out.par_rows_mut().enumerate().for_each(|(y, row)| {
        let fy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, (sh - 1) as f32);
        let row_off = y * w;
        for (x, o) in row.chunks_exact_mut(3).enumerate() {
            let i = row_off + x;
            let face_m = face.map(|f| f.get(i).copied().unwrap_or(0.0)).unwrap_or(0.0);
            let m = mask[i].max(face_m);
            if m <= 1e-4 {
                continue;
            }
            let fx = x_coords[x];
            let gl = if lines > 0.0 {
                match face {
                    Some(fm) => (fm.get(i).copied().unwrap_or(0.0) * 2.5).min(1.0),
                    None => sample_plane_bilin(&gate_line_s, sw, sh, fx, fy),
                }
            } else {
                0.0
            };
            let gs = if spots > 0.0 { sample_plane_bilin(&gate_spot_s, sw, sh, fx, fy) } else { 0.0 };
            if gl <= 0.0 && gs <= 0.0 {
                continue;
            }
            let c = [o[0], o[1], o[2]];
            let f = sample_img_bilin(&far_small, fx, fy);
            let darker = luma(f) - luma(c);
            let mut patch = f;
            let mut weight = 0.0;
            if gl > 0.0 {
                let (strength, not_dark) = match face {
                    Some(_) => (0.35, smoothstep(0.13, 0.21, luma(c))),
                    None => (1.0, 1.0),
                };
                weight = strength
                    * smoothstep(0.002, 0.02, darker)
                    * (1.0 - smoothstep(0.22, 0.40, darker))
                    * not_dark
                    * lines
                    * gl;
            }
            if gs > 0.0 {
                let n = sample_img_bilin(&near_small, fx, fy);
                let deviates = (0..3).fold(0.0f32, |v, ch| v.max((c[ch] - n[ch]).abs()));
                let spot = smoothstep(0.04, 0.14, deviates) * (1.0 - smoothstep(0.45, 0.60, darker))
                    * spots * gs * b.spot_response(c, n, darker);
                if spot > weight {
                    weight = spot;
                    patch = n;
                }
            }
            let blend = weight * m;
            if blend > 0.0 {
                for ch in 0..3 {
                    o[ch] = clamp01(c[ch] + (patch[ch] - c[ch]) * blend);
                }
            }
        }
    });
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skin_field(w: usize, h: usize) -> ImageF {
        let mut img = ImageF::new(w, h);
        for i in 0..w * h {
            img.set(i, [0.9, 0.74, 0.64]);
        }
        img
    }

    #[test]
    fn redness_pigment_and_fine_texture_are_independent() {
        let near = [0.8,0.6,0.5];
        for i in 0..3 {
            let mut b = Blemish {acne:100.,freckles:0.,pimples:0.,moles:0.,..Default::default()};
            match i { 0 => b.freckles=100., 1 => b.pimples=100., _ => b.moles=100. }
            for (j,(pixel,delta)) in [([0.6,0.4,0.3],0.2),([0.82,0.45,0.38],0.1),([0.87,0.67,0.57],-0.07)].into_iter().enumerate() {
                assert_eq!(b.spot_response(pixel,near,delta), if i==j {1.} else {0.});
            }
        }
    }

    #[test]
    fn components_are_measured() {
        // two blobs: a round one and a long thin one
        let (w, h) = (40, 20);
        let mut marks = vec![false; w * h];
        for y in 10..14 {
            for x in 4..8 {
                marks[y * w + x] = true;
            }
        }
        for x in 20..36 {
            marks[5 * w + x] = true;
        }
        let (labels, found) = components(&marks, w, h);
        assert_eq!(found.len(), 2);
        // labels follow the scan: the line lies in row 5, the blob in rows 10 to 13
        assert_eq!((found[0].longest(), found[0].thickness()), (16, 1.0));
        assert_eq!((found[1].width(), found[1].height(), found[1].area), (4, 4, 16));
        assert_eq!(labels[5 * w + 30], 1);
        assert_eq!(labels[11 * w + 5], 2);
        assert_eq!(labels[0], 0);
    }

    #[test]
    fn small_spots_are_filled_in_and_wide_objects_stay() {
        // a skin field with one small red spot, a wide dark patch and a wide red one
        let (w, h) = (320, 200);
        let mut img = skin_field(w, h);
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f32 - 100.0, y as f32 - 100.0);
                let spot = (dx * dx + dy * dy).sqrt() < 3.0;
                let dark = x > 230 && x < 250 && y > 60 && y < 140;
                let red = x > 40 && x < 100 && y > 160 && y < 190;
                let colour = if spot || red { [0.75, 0.42, 0.38] } else { [0.4, 0.2, 0.15] };
                if spot || dark || red {
                    img.set(y * w + x, colour);
                }
            }
        }
        let out = apply(&img, &Blemish { acne: 100.0, ..Default::default() }).unwrap();
        assert!((out.get(100 * w + 100)[1] - 0.74).abs() < 0.08, "the small spot is filled in");
        assert!((out.get(100 * w + 240)[1] - 0.2).abs() < 0.06, "the wide dark patch stays");
        assert!((out.get(175 * w + 70)[1] - 0.42).abs() < 0.06, "the wide red patch stays");
        assert!(apply(&img, &Blemish::default()).is_none());
    }

    #[test]
    fn dark_circles_are_flattened_toward_the_local_tone() {
        let (w, h) = (64, 64);
        let mut img = skin_field(w, h);
        // 眼下一条窄的暗带（比局部色调尺度窄，所以会被拉亮）
        for y in 20..40 {
            for x in 30..32 {
                img.set(y * w + x, [0.70, 0.55, 0.47]);
            }
        }
        let mut mask = vec![0.0f32; w * h];
        for y in 20..40 {
            for x in 20..44 {
                mask[y * w + x] = 1.0;
            }
        }
        let out = tone_flatten(&img, &mask, 1.0).expect("changed");
        assert!(luma(out.get(25 * w + 31)) > luma(img.get(25 * w + 31)) + 0.01, "暗带被拉回局部色调");
        assert_eq!(out.get(5 * w + 5), img.get(5 * w + 5), "掩膜外不动");
        assert!(tone_flatten(&img, &mask, 0.0).is_none());
    }

    #[test]
    fn faint_lines_are_softened_and_dark_strokes_are_not() {
        let (w, h) = (320, 200);
        let mut img = skin_field(w, h);
        for x in 60..260 {
            img.set(100 * w + x, [0.7, 0.55, 0.47]);
            img.set(30 * w + x, [0.2, 0.14, 0.1]);
        }
        let out = apply(&img, &Blemish { wrinkles: [100.0, 0.0, 0.0, 0.0, 0.0, 0.0], ..Default::default() }).unwrap();
        let mid = out.get(100 * w + 160);
        assert!((mid[1] - 0.74).abs() < 0.06, "the faint line is filled in: {mid:?}");
        let stroke = out.get(30 * w + 160);
        assert!((stroke[1] - 0.14).abs() < 0.04, "a much darker stroke is a brow, not a wrinkle: {stroke:?}");
    }
}
