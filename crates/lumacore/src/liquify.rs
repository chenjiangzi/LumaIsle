//! 液化（第 13 组）：手动局部形变。
//!
//! 原版用一张网格（mesh）把拖动交给后端字段；这里用一组圆形推挤近似同一效果：每次拖动记一个
//! 「圆心 + 位移 + 半径」，按半径做平滑衰减，最后用反向映射加双线性采样重排像素。坐标按长边
//! 归一化，所以预览、缩略图和导出共用同一份数据，落到什么尺寸都一致。

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::image::ImageF;

/// Liquify brush tool modes (backward-compatible extension over `Push`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushKind {
    #[default]
    Push,
    /// Pulls pixels inward toward brush center (收缩).
    Pinch,
    /// Expands pixels outward from brush center (膨胀).
    Bloat,
    /// Locally restores pixels back toward their un-liquified positions (还原).
    Restore,
    /// Relaxes the existing deformation toward its local mean (平滑).
    Smooth,
    TwirlCw,
    TwirlCcw,
    PushLeft,
    Freeze,
    Thaw,
}

impl BrushKind {
    pub fn is_mask(self) -> bool {
        matches!(self, Self::Freeze | Self::Thaw)
    }
}

/// One radial liquify brush dab.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushStroke {
    pub kind: BrushKind,
    /// Brush center normalized to 0..1 of image width and height.
    pub center: [f32; 2],
    /// Reach of the brush, relative to the longest edge.
    pub radius: f32,
    /// 0..1 intensity.
    pub strength: f32,
}

/// One drag of the brush.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Push {
    /// Where the brush grabbed, normalised to 0..1 of width and height
    pub from: [f32; 2],
    /// Where it was dragged to
    pub to: [f32; 2],
    /// Reach of the brush, relative to the longest edge
    pub radius: f32,
    /// 0..1: how much of the drag reaches the pixels
    pub strength: f32,
}

/// The whole liquefaction of one photo: a list of pushes plus optional radial brush strokes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Liquify {
    pub pushes: Vec<Push>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strokes: Vec<BrushStroke>,
    /// Number of pushes preceding each dab. Legacy files applied all pushes first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stroke_push_counts: Vec<usize>,
    /// Half-open dab ranges recorded by a single mask, smooth or left-push drag.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mask_drags: Vec<[usize; 2]>,
    /// Retouching shares the post-crop coordinate space and the stage 13 preview cache.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repairs: Vec<crate::repair::Stroke>,
    /// Per-person edits are bound to this photo, like repairs, not pasted with a preset.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faces: Vec<crate::people::FaceEdit>,
}

impl Liquify {
    pub fn is_identity(&self) -> bool {
        self.repairs.is_empty() && self.warp_is_identity() && !self.faces.iter().any(crate::people::FaceEdit::active)
    }

    fn warp_is_identity(&self) -> bool {
        self.pushes.iter().all(|p| p.strength <= 0.0 || p.radius <= 0.0 || p.from == p.to)
            && self
                .strokes
                .iter()
                .all(|s| s.strength <= 0.0 || s.radius <= 0.0
                    || matches!(s.kind, BrushKind::Restore | BrushKind::Smooth) || s.kind.is_mask())
    }

    pub fn total_count(&self) -> usize {
        let mut count = self.pushes.len() + self.strokes.len();
        for &[start, end] in &self.mask_drags {
            count = count.saturating_sub(end.saturating_sub(start).saturating_sub(1));
        }
        count
    }

    /// Records a drag; drags that would not move anything are dropped.
    pub fn push(&mut self, push: Push) {
        if push.strength > 0.0 && push.radius > 0.0 && push.from != push.to {
            self.stroke_push_counts.resize(self.strokes.len(), self.pushes.len());
            self.pushes.push(push);
        }
    }

    /// Records a radial brush dab in the order it was applied.
    pub fn add_stroke(&mut self, stroke: BrushStroke) {
        if stroke.strength > 0.0 && stroke.radius > 0.0 {
            self.stroke_push_counts.resize(self.strokes.len(), self.pushes.len());
            self.stroke_push_counts.push(self.pushes.len());
            self.strokes.push(stroke);
        }
    }

    pub fn paint_freeze(&mut self, dabs: Vec<BrushStroke>) {
        self.record_path(dabs.into_iter().filter(|s| s.kind.is_mask()));
    }

    pub fn smooth(&mut self, dabs: Vec<BrushStroke>) {
        if !self.warp_is_identity() {
            self.record_path(dabs.into_iter().filter(|s| s.kind == BrushKind::Smooth));
        }
    }

    pub fn push_left(&mut self, dabs: Vec<BrushStroke>) {
        if dabs.len() >= 2 && dabs.iter().all(|s| s.kind == BrushKind::PushLeft) {
            self.record_path(dabs.into_iter());
        }
    }

    fn record_path(&mut self, dabs: impl Iterator<Item = BrushStroke>) {
        let start = self.strokes.len();
        for dab in dabs {
            self.add_stroke(dab);
        }
        if self.strokes.len() > start + 1 {
            self.mask_drags.push([start, self.strokes.len()]);
        }
    }

    pub fn has_freeze(&self) -> bool {
        self.strokes.iter().rev().find(|s| s.kind == BrushKind::Freeze
            || (s.kind == BrushKind::Thaw && s.radius >= 1. && s.center == [0.5, 0.5] && s.strength >= 1.))
            .is_some_and(|s| s.kind == BrushKind::Freeze)
    }

    pub fn clear_freeze(&mut self) {
        if self.has_freeze() {
            // The inner 80% covers the frame diagonal. Preserve previously protected edits.
            self.add_stroke(BrushStroke { kind: BrushKind::Thaw, center: [0.5, 0.5], radius: 1., strength: 1. });
        }
    }

    /// Preview-only coverage, independent of image pixels. Match export's falloff.
    pub fn freeze_mask(&self, w: usize, h: usize) -> Vec<u8> {
        let mut mask = vec![0f32; w * h];
        for s in self.strokes.iter().filter(|s| s.kind.is_mask() && s.radius > 0.) {
            let r = s.radius * w.max(h) as f32;
            let cx = s.center[0] * w as f32 - 0.5;
            let cy = s.center[1] * h as f32 - 0.5;
            for y in (cy - r).floor() as usize..((cy + r).ceil() as usize).min(h) {
                for x in (cx - r).floor() as usize..((cx + r).ceil() as usize).min(w) {
                    let d2 = (x as f32 - cx).powi(2) + (y as f32 - cy).powi(2);
                    update_freeze(&mut mask[y * w + x], s.kind, s.strength, d2 / (r * r));
                }
            }
        }
        mask.into_iter().map(|v| (v * 255.).round() as u8).collect()
    }

    pub fn clear(&mut self) {
        self.repairs.clear();
        self.faces.clear();
        self.clear_warp();
    }

    pub fn clear_warp(&mut self) {
        self.pushes.clear();
        self.strokes.clear();
        self.stroke_push_counts.clear();
        self.mask_drags.clear();
    }

    /// Drops the last stroke or drag.
    pub fn undo(&mut self) {
        self.stroke_push_counts.resize(self.strokes.len(), self.pushes.len());
        if self.stroke_push_counts.last().is_some_and(|&n| n >= self.pushes.len()) {
            let mut keep = self.strokes.len() - 1;
            if let Some(&[start, end]) = self.mask_drags.last() {
                if end == self.strokes.len() && start < end {
                    keep = start;
                    self.mask_drags.pop();
                }
            }
            self.stroke_push_counts.truncate(keep);
            self.strokes.truncate(keep);
        } else {
            self.pushes.pop();
        }
    }
}

#[inline]
fn update_freeze(mask: &mut f32, kind: BrushKind, strength: f32, d2: f32) {
    let t = ((1. - d2) / 0.36).clamp(0., 1.);
    let coverage = t * t * (3. - 2. * t) * strength.clamp(0., 1.);
    // Subtract the actual dab coverage, including the soft edge. Clamping to
    // its complement instead leaves a ring after two identical opposite dabs.
    *mask = if kind == BrushKind::Freeze { mask.max(coverage) } else { (*mask - coverage).max(0.) };
}

struct ActiveStroke {
    prior_pushes: usize,
    kind: BrushKind,
    lateral: [f32; 2],
    cx: f32,
    cy: f32,
    strength: f32,
    r2: f32,
    inv_r2: f32,
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
}

/// Precomputed pixel-space push with tight bounding box and sqrt-free falloff constants.
struct ActivePush {
    index: usize,
    cx: f32,
    cy: f32,
    dx_s: f32,
    dy_s: f32,
    r2: f32,
    inv_r2: f32,
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
}

/// Bilinear read of `img` at (x, y) in pixel coordinates, clamped at the border.
#[inline]
pub(crate) fn sample(img: &ImageF, x: f32, y: f32) -> [f32; 3] {
    let (w, h) = (img.w, img.h);
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let (p00, p10) = ((y0 * w + x0) * 3, (y0 * w + x1) * 3);
    let (p01, p11) = ((y1 * w + x0) * 3, (y1 * w + x1) * 3);
    let d = &img.data;
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    [
        lerp(lerp(d[p00], d[p10], fx), lerp(d[p01], d[p11], fx), fy),
        lerp(lerp(d[p00 + 1], d[p10 + 1], fx), lerp(d[p01 + 1], d[p11 + 1], fx), fy),
        lerp(lerp(d[p00 + 2], d[p10 + 2], fx), lerp(d[p01 + 2], d[p11 + 2], fx), fy),
    ]
}

/// Applies every push to `img`; None when there is nothing to do.
pub fn apply(img: &ImageF, liquify: &Liquify) -> Option<ImageF> {
    apply_offset(img, liquify, [0.0, 0.0])
}

/// 同上，但采样点整体偏移 `offset` 像素。
pub fn apply_offset(img: &ImageF, liquify: &Liquify, offset: [f32; 2]) -> Option<ImageF> {
    try_apply_offset(img, liquify, offset).ok().flatten()
}

/// Preview and export must surface a failed generative fill to the caller.
pub(crate) fn try_apply(img: &ImageF, liquify: &Liquify) -> Result<Option<ImageF>, String> {
    try_apply_offset(img, liquify, [0., 0.])
}

fn try_apply_offset(img: &ImageF, liquify: &Liquify, offset: [f32; 2]) -> Result<Option<ImageF>, String> {
    if img.w == 0 || img.h == 0 || liquify.is_identity() {
        return Ok(None);
    }
    let faces = crate::people::apply(img, &liquify.faces)?;
    let mut result = warp(faces.as_ref().unwrap_or(img), liquify, offset).or(faces);
    if !liquify.repairs.is_empty() {
        result = Some(crate::repair::apply(result.as_ref().unwrap_or(img), &liquify.repairs)?);
    }
    Ok(result)
}

fn warp(img: &ImageF, liquify: &Liquify, offset: [f32; 2]) -> Option<ImageF> {
    if liquify.warp_is_identity() {
        return None;
    }
    let (w, h) = (img.w, img.h);
    let (wf, hf) = (w as f32, h as f32);
    let long = wf.max(hf);
    let zero_off = offset[0] == 0.0 && offset[1] == 0.0;

    let mut active: Vec<ActivePush> = Vec::with_capacity(liquify.pushes.len());
    let (mut uy0, mut uy1) = (h, 0usize);
    for (index, p) in liquify.pushes.iter().enumerate() {
        if p.strength <= 0.0 || p.radius <= 0.0 || p.from == p.to {
            continue;
        }
        let radius = p.radius * long;
        let cx = p.from[0] * wf - 0.5 - offset[0];
        let cy = p.from[1] * hf - 0.5 - offset[1];
        let x0 = ((cx - radius).floor().max(0.0) as usize).min(w);
        let x1 = ((cx + radius).ceil().max(0.0) as usize + 1).min(w);
        let y0 = ((cy - radius).floor().max(0.0) as usize).min(h);
        let y1 = ((cy + radius).ceil().max(0.0) as usize + 1).min(h);
        if x0 >= x1 || y0 >= y1 {
            continue;
        }
        uy0 = uy0.min(y0);
        uy1 = uy1.max(y1);
        let r2 = radius * radius;
        active.push(ActivePush {
            index,
            cx,
            cy,
            dx_s: (p.to[0] - p.from[0]) * wf * p.strength,
            dy_s: (p.to[1] - p.from[1]) * hf * p.strength,
            r2,
            inv_r2: 1.0 / r2,
            x0,
            x1,
            y0,
            y1,
        });
    }
    let mut active_strokes: Vec<ActiveStroke> = Vec::with_capacity(liquify.strokes.len());
    for (index, s) in liquify.strokes.iter().enumerate() {
        if s.strength <= 0.0 || s.radius <= 0.0 {
            continue;
        }
        // Adapted from PhotoCraft (MIT), storytold/photocraft f58d30c,
        // liquify.rs. Left of a stroke in screen coordinates is (dy, -dx).
        let mut lateral = [0.; 2];
        let mut center = s.center;
        if s.kind == BrushKind::PushLeft {
            if index == 0 || liquify.mask_drags.iter().any(|range| range[0] == index) { continue; }
            let prev = &liquify.strokes[index - 1];
            if prev.kind != BrushKind::PushLeft { continue; }
            lateral = [(s.center[1] - prev.center[1]) * hf, (prev.center[0] - s.center[0]) * wf];
            center = [(s.center[0] + prev.center[0]) * 0.5, (s.center[1] + prev.center[1]) * 0.5];
        }
        let radius = s.radius * long;
        let cx = center[0] * wf - 0.5 - offset[0];
        let cy = center[1] * hf - 0.5 - offset[1];
        let x0 = ((cx - radius).floor().max(0.0) as usize).min(w);
        let x1 = ((cx + radius).ceil().max(0.0) as usize + 1).min(w);
        let y0 = ((cy - radius).floor().max(0.0) as usize).min(h);
        let y1 = ((cy + radius).ceil().max(0.0) as usize + 1).min(h);
        if x0 >= x1 || y0 >= y1 {
            continue;
        }
        uy0 = uy0.min(y0);
        uy1 = uy1.max(y1);
        let r2 = radius * radius;
        active_strokes.push(ActiveStroke {
            prior_pushes: liquify.stroke_push_counts.get(index).copied().unwrap_or(liquify.pushes.len()),
            kind: s.kind,
            lateral,
            cx,
            cy,
            strength: s.strength.clamp(0.0, 1.0),
            r2,
            inv_r2: 1.0 / r2,
            x0,
            x1,
            y0,
            y1,
        });
    }
    if active.is_empty() && active_strokes.is_empty() && zero_off {
        return Some(img.clone_par());
    }

    // Interleave the two legacy arrays before splitting at the points where
    // a whole neighbourhood of the preceding deformation must be available.
    let mut ordered = Vec::with_capacity(active.len() + active_strokes.len());
    let mut pushes = active.iter().peekable();
    for s in &active_strokes {
        while pushes.peek().is_some_and(|p| p.index < s.prior_pushes) {
            ordered.push(Dab::Push(pushes.next().unwrap()));
        }
        ordered.push(Dab::Stroke(s));
    }
    ordered.extend(pushes.map(Dab::Push));
    let smooth = active_strokes.iter().any(|s| s.kind == BrushKind::Smooth);
    // Until the final pass, reuse the output buffer for (dx, dy, freeze).
    // Projects without Smooth still render directly into a copy of the source.
    let mut out = if smooth { ImageF::new(w, h) } else { img.clone_par() };
    let mut start = 0;
    for (i, dab) in ordered.iter().enumerate() {
        if let Dab::Stroke(s) = dab {
            if s.kind == BrushKind::Smooth {
                if start < i {
                    warp_rows(&mut out, &ordered[start..i], uy0..uy1, None, offset, true);
                }
                smooth_field(&mut out, s);
                start = i + 1;
            }
        }
    }
    let rows = if smooth || !zero_off { 0..h } else { uy0..uy1 };
    warp_rows(&mut out, &ordered[start..], rows, Some(img), offset, smooth);
    Some(out)
}

enum Dab<'a> { Push(&'a ActivePush), Stroke(&'a ActiveStroke) }

// Adapted from PhotoCraft f58d30c (MIT), crates/algo/src/liquify.rs, Smooth.
// Snapshot the eight-neighbour displacement mean before writing the dab.
// The sampling distance scales with the brush and the temporary grid is at
// most 129 x 129 nodes, even when a large RAW frame is edited at full size.
fn smooth_field(field: &mut ImageF, s: &ActiveStroke) {
    let w = field.w;
    let (dx, dy) = (s.x1 - s.x0 - 1, s.y1 - s.y0 - 1);
    let step = (dx.max(dy) as f32 / 128.).max(1.);
    let gap = (s.r2.sqrt() * 0.125).max(1.);
    let cols = (dx as f32 / step).ceil() as usize + 1;
    let rows = (dy as f32 / step).ceil() as usize + 1;
    let mut mean = ImageF::new(cols, rows);
    for j in 0..rows {
        let y = s.y0 as f32 + j as f32 * step;
        for i in 0..cols {
            let x = s.x0 as f32 + i as f32 * step;
            let mut v = [0.; 3];
            for (u, t) in [(-1., 0.), (1., 0.), (0., -1.), (0., 1.),
                           (-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
                let d = sample(field, x + u * gap, y + t * gap);
                v[0] += d[0] * 0.125;
                v[1] += d[1] * 0.125;
            }
            mean.set(j * cols + i, v);
        }
    }
    field.data[s.y0 * w * 3..s.y1 * w * 3]
        .par_chunks_mut(w * 3)
        .enumerate()
        .for_each(|(j, row)| {
            let dy = (s.y0 + j) as f32 - s.cy;
            for x in s.x0..s.x1 {
                let dx = x as f32 - s.cx;
                let d2 = dx * dx + dy * dy;
                let p = x * 3;
                if d2 >= s.r2 || row[p + 2] >= 1. { continue; }
                let a = 1. - d2 * s.inv_r2;
                let k = 0.5 * s.strength * a * a * (1. - row[p + 2]);
                let target = sample(&mean, (x - s.x0) as f32 / step, j as f32 / step);
                row[p] += (target[0] - row[p]) * k;
                row[p + 1] += (target[1] - row[p + 1]) * k;
            }
        });
}

fn warp_rows(out: &mut ImageF, dabs: &[Dab], rows: std::ops::Range<usize>,
             source: Option<&ImageF>, offset: [f32; 2], field: bool) {
    let w = out.w;
    let all = source.is_some() && (field || offset != [0., 0.]);
    out.data[rows.start * w * 3..rows.end * w * 3]
        .par_chunks_mut(w * 3)
        .enumerate()
        .for_each(|(dy_row, row)| {
            let y = rows.start + dy_row;
            let yf = y as f32;
            let mut ordered = Vec::with_capacity(dabs.len());
            let (mut rx0, mut rx1) = (w, 0usize);
            for dab in dabs {
                let (x0, x1, y0, y1) = match dab {
                    Dab::Push(p) => (p.x0, p.x1, p.y0, p.y1),
                    Dab::Stroke(s) => (s.x0, s.x1, s.y0, s.y1),
                };
                if y >= y0 && y < y1 {
                    rx0 = rx0.min(x0);
                    rx1 = rx1.max(x1);
                    ordered.push(dab);
                }
            }
            let (x_start, x_end) = if all { (0, w) } else { (rx0, rx1) };
            for x in x_start..x_end {
                let xf = x as f32;
                let p3 = x * 3;
                let (mut ox, mut oy, mut frozen) = if field {
                    (row[p3], row[p3 + 1], row[p3 + 2])
                } else { (0., 0., 0.) };
                for dab in &ordered {
                    let s = match dab {
                        Dab::Push(p) => {
                            let dx = xf - p.cx;
                            let dy = yf - p.cy;
                            let d2 = dx * dx + dy * dy;
                            if d2 < p.r2 {
                                let a = 1.0 - d2 * p.inv_r2;
                                let wt = a * a * (1.0 - frozen);
                                ox += p.dx_s * wt;
                                oy += p.dy_s * wt;
                            }
                            continue;
                        }
                        Dab::Stroke(s) => s,
                    };
                    let dx = xf - s.cx;
                    let dy = yf - s.cy;
                    let d2 = dx * dx + dy * dy;
                    if d2 < s.r2 {
                        let a = 1.0 - d2 * s.inv_r2;
                        let wt = a * a * (1.0 - frozen);
                        match s.kind {
                            BrushKind::Freeze | BrushKind::Thaw => {
                                update_freeze(&mut frozen, s.kind, s.strength, d2 * s.inv_r2);
                            }
                            BrushKind::TwirlCw | BrushKind::TwirlCcw => {
                                // PhotoCraft inverse rotation, applied to this engine's displacement field.
                                let angle = if s.kind == BrushKind::TwirlCw { -0.12 } else { 0.12 };
                                let (sn, cs) = (angle * s.strength * wt).sin_cos();
                                let (u, v) = (dx - ox, dy - oy);
                                ox = dx - (u * cs - v * sn);
                                oy = dy - (u * sn + v * cs);
                            }
                            BrushKind::PushLeft => {
                                ox += s.lateral[0] * s.strength * wt;
                                oy += s.lateral[1] * s.strength * wt;
                            }
                            BrushKind::Pinch => {
                                // Pull pixels inward -> inverse map samples outward
                                let k = 0.45 * s.strength * wt;
                                ox -= dx * k;
                                oy -= dy * k;
                            }
                            BrushKind::Bloat => {
                                // Expand pixels outward -> inverse map samples inward
                                let k = 0.45 * s.strength * wt;
                                ox += dx * k;
                                oy += dy * k;
                            }
                            BrushKind::Restore => {
                                // Locally attenuate prior displacement back toward identity
                                let keep = (1.0 - s.strength * wt).clamp(0.0, 1.0);
                                ox *= keep;
                                oy *= keep;
                            }
                            BrushKind::Push => {}
                            BrushKind::Smooth => unreachable!("Smooth runs between row passes"),
                        }
                    }
                }
                if let Some(img) = source {
                    if ox != 0. || oy != 0. || offset != [0., 0.] {
                        let c = sample(img, xf + offset[0] - ox, yf + offset[1] - oy);
                        row[p3..p3 + 3].copy_from_slice(&c);
                    } else if field {
                        row[p3..p3 + 3].copy_from_slice(&img.row(y)[p3..p3 + 3]);
                    }
                } else {
                    row[p3..p3 + 3].copy_from_slice(&[ox, oy, frozen]);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(w: usize, h: usize) -> ImageF {
        let mut img = ImageF::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.set(y * w + x, [x as f32 / w as f32, y as f32 / h as f32, 0.5]);
            }
        }
        img
    }

    #[test]
    fn smooth_relaxes_a_peak_and_spreads_motion_without_blurring_the_source() {
        let mut image = grid(201, 161);
        // Horizontal motion should keep a one-pixel pattern of alternating rows sharp.
        for (i, pixel) in image.data.chunks_exact_mut(3).enumerate() {
            pixel[2] = ((i / image.w) % 2) as f32;
        }
        let center = 80 * image.w + 100;
        let mut lq = Liquify::default();
        let smooth = BrushStroke { kind: BrushKind::Smooth, center: [0.5, 0.5], radius: 0.32, strength: 1. };
        lq.smooth(vec![smooth]);
        assert_eq!(lq.total_count(), 0);
        lq.push(Push { from: smooth.center, to: [0.52, 0.5], radius: 0.06, strength: 1. });
        let before = apply(&image, &lq).unwrap();
        lq.smooth(vec![smooth, BrushStroke { center: [0.53, 0.5], ..smooth }]);
        let after = apply(&image, &lq).unwrap();
        assert!(before.get(center)[0] < after.get(center)[0]);
        assert!(after.get(center)[0] < image.get(center)[0]);
        // Restore alone cannot move previously unaffected pixels into the slope.
        assert_eq!(before.get(center + 14), image.get(center + 14));
        assert!(after.get(center + 14)[0] < before.get(center + 14)[0]);
        assert_eq!(after.get(center + 75), image.get(center + 75));
        assert!(after.data.chunks_exact(3).zip(image.data.chunks_exact(3)).all(|(a, b)| a[2] == b[2]));
        assert_eq!(lq.total_count(), 2);
        let mut loaded: Liquify = serde_json::from_str(&serde_json::to_string(&lq).unwrap()).unwrap();
        assert_eq!(apply(&image, &loaded).unwrap().data, after.data);
        loaded.undo();
        assert_eq!(apply(&image, &loaded).unwrap().data, before.data);
    }

    #[test]
    fn smooth_respects_freeze_and_only_relaxes_prior_motion() {
        let image = grid(101, 81);
        let center = 40 * image.w + 50;
        let push = Push { from: [0.5, 0.5], to: [0.53, 0.5], radius: 0.08, strength: 1. };
        let smooth = BrushStroke { kind: BrushKind::Smooth, center: push.from, radius: 0.3, strength: 1. };
        let mut lq = Liquify::default();
        lq.push(push);
        let moved = apply(&image, &lq).unwrap();
        lq.add_stroke(BrushStroke { kind: BrushKind::Freeze, radius: 0.05, ..smooth });
        lq.smooth(vec![smooth]);
        assert_eq!(apply(&image, &lq).unwrap().get(center), moved.get(center));
        lq.clear_freeze();
        lq.smooth(vec![smooth]);
        let softened = apply(&image, &lq).unwrap().get(center)[0];
        assert!(softened > moved.get(center)[0]);
        lq.push(push);
        let again = apply(&image, &lq).unwrap().get(center)[0];
        assert!((softened - again - 0.03).abs() < 1e-6);
    }

    #[test]
    fn twirls_rotate_in_opposite_directions_and_respect_freeze() {
        let image = grid(101,81);
        let mut warp = Liquify::default();
        let dab = BrushStroke { kind: BrushKind::TwirlCw, center: [0.5,0.5], radius: 0.3, strength: 1. };
        let x = 40*101+60;
        warp.add_stroke(dab);
        assert!(apply(&image,&warp).unwrap().get(x)[1] < image.get(x)[1]);
        warp.clear_warp();
        warp.add_stroke(BrushStroke { kind: BrushKind::TwirlCcw, ..dab });
        assert!(apply(&image,&warp).unwrap().get(x)[1] > image.get(x)[1]);
        warp.clear_warp();
        warp.add_stroke(BrushStroke { kind: BrushKind::Freeze, ..dab });
        warp.add_stroke(dab);
        assert_eq!(apply(&image,&warp).unwrap().get(x),image.get(x));
    }

    #[test]
    fn left_push_is_perpendicular_and_undo_keeps_separate_paths() {
        let image = grid(101,81);
        let mut warp = Liquify::default();
        let a = BrushStroke { kind: BrushKind::PushLeft, center: [0.46,0.5], radius: 0.15, strength: 0.5 };
        warp.push_left(vec![a, BrushStroke { center: [0.54,0.5], ..a }]);
        let x = 40*101+50;
        let first = apply(&image,&warp).unwrap();
        assert!(first.get(x)[1] > image.get(x)[1]);
        assert_eq!(first.get(x)[0],image.get(x)[0]);
        warp.push_left(vec![BrushStroke { center: [0.75,0.5], ..a }, BrushStroke { center: [0.75,0.55], ..a }]);
        let second = apply(&image,&warp).unwrap();
        assert_eq!(second.get(x),first.get(x));
        assert!(second.get(x+25)[0] < first.get(x+25)[0]);
        assert_eq!(warp.total_count(),2);
        warp.undo();
        assert_eq!(apply(&image,&warp).unwrap().data,first.data);
    }

    #[test]
    fn no_pushes_means_no_work() {
        let img = grid(64, 48);
        assert!(apply(&img, &Liquify::default()).is_none());
        let mut only_zero = Liquify::default();
        only_zero.push(Push { from: [0.5, 0.5], to: [0.5, 0.5], radius: 0.2, strength: 1.0 });
        assert!(only_zero.pushes.is_empty(), "a drag that does not move is dropped");
        assert!(apply(&img, &only_zero).is_none());
    }

    #[test]
    fn a_drag_pulls_pixels_towards_the_brush_and_leaves_the_rest() {
        let img = grid(80, 80);
        let mut lq = Liquify::default();
        // push the centre half a radius to the right
        lq.push(Push { from: [0.5, 0.5], to: [0.6, 0.5], radius: 0.5, strength: 1.0 });
        let out = apply(&img, &lq).unwrap();
        assert_eq!((out.w, out.h), (img.w, img.h));
        // a pixel just left of the brush centre now shows what used to be further left
        let before = img.get(40 * 80 + 32);
        let after = out.get(40 * 80 + 32);
        assert!(after[0] < before[0], "the drag moved the texture right: {after:?} vs {before:?}");
        // far outside the reach nothing changes
        let corner = out.get(0);
        assert!((corner[0] - img.get(0)[0]).abs() < 1e-6 && (corner[1] - img.get(0)[1]).abs() < 1e-6);
    }

    #[test]
    fn strength_and_radius_scale_the_result() {
        let img = grid(80, 80);
        let strong = {
            let mut lq = Liquify::default();
            lq.push(Push { from: [0.5, 0.5], to: [0.6, 0.5], radius: 0.5, strength: 1.0 });
            apply(&img, &lq).unwrap()
        };
        let weak = {
            let mut lq = Liquify::default();
            lq.push(Push { from: [0.5, 0.5], to: [0.6, 0.5], radius: 0.5, strength: 0.3 });
            apply(&img, &lq).unwrap()
        };
        let tight = {
            let mut lq = Liquify::default();
            lq.push(Push { from: [0.5, 0.5], to: [0.6, 0.5], radius: 0.1, strength: 1.0 });
            apply(&img, &lq).unwrap()
        };
        let at = |i: &ImageF, x: usize, y: usize| i.get(y * 80 + x)[0];
        assert!(at(&strong, 40, 40) < at(&weak, 40, 40), "a weaker drag moves less");
        assert!(at(&tight, 40, 40) > at(&strong, 40, 40), "a smaller brush moves less at its centre");
        // a small brush leaves the outskirts alone where a big one does not
        assert!((at(&tight, 30, 40) - at(&img, 30, 40)).abs() < 1e-6);
        assert!((at(&strong, 30, 40) - at(&img, 30, 40)).abs() > 1e-4);
    }

    #[test]
    fn pinch_and_bloat_deform_radially_in_opposite_directions() {
        let img = grid(80, 80);
        let mut pinch = Liquify::default();
        pinch.add_stroke(BrushStroke {
            kind: BrushKind::Pinch,
            center: [0.5, 0.5],
            radius: 0.4,
            strength: 1.0,
        });
        let mut bloat = Liquify::default();
        bloat.add_stroke(BrushStroke {
            kind: BrushKind::Bloat,
            center: [0.5, 0.5],
            radius: 0.4,
            strength: 1.0,
        });
        let out_pinch = apply(&img, &pinch).unwrap();
        let out_bloat = apply(&img, &bloat).unwrap();
        let orig_x = img.get(40 * 80 + 50)[0];
        let pinch_x = out_pinch.get(40 * 80 + 50)[0];
        let bloat_x = out_bloat.get(40 * 80 + 50)[0];
        assert!(pinch_x > orig_x + 0.01, "pinch pulls outer pixels inward: {pinch_x} vs {orig_x}");
        assert!(bloat_x < orig_x - 0.01, "bloat expands inner pixels outward: {bloat_x} vs {orig_x}");
        assert_eq!(pinch.total_count(), 1);
    }

    #[test]
    fn restore_brush_attenuates_prior_push_locally() {
        let img = grid(80, 80);
        let mut lq = Liquify::default();
        lq.push(Push { from: [0.5, 0.5], to: [0.65, 0.5], radius: 0.45, strength: 1.0 });
        let pushed = apply(&img, &lq).unwrap();
        assert!((pushed.get(40 * 80 + 40)[0] - img.get(40 * 80 + 40)[0]).abs() > 0.02);

        lq.add_stroke(BrushStroke {
            kind: BrushKind::Restore,
            center: [0.5, 0.5],
            radius: 0.25,
            strength: 1.0,
        });
        let restored = apply(&img, &lq).unwrap();
        let diff_center = (restored.get(40 * 80 + 40)[0] - img.get(40 * 80 + 40)[0]).abs();
        assert!(diff_center < 0.01, "restore should bring center back near original, diff={diff_center}");
    }

    #[test]
    fn freeze_drag_undo_removes_every_dab_at_once() {
        let mut lq = Liquify::default();
        let dab = BrushStroke { kind: BrushKind::Freeze, center: [0.5, 0.5], radius: 0.1, strength: 1.0 };
        lq.paint_freeze(vec![dab, BrushStroke { center: [0.55, 0.5], ..dab }]);
        assert_eq!(lq.total_count(), 1);
        lq.undo();
        assert_eq!(lq, Liquify::default());
    }

    #[test]
    fn matching_thaw_removes_the_entire_feather_before_the_next_push() {
        let img = grid(101, 81);
        let mut plain = Liquify::default();
        let mut masked = Liquify::default();
        let freeze = BrushStroke { kind: BrushKind::Freeze, center: [0.45, 0.45], radius: 0.18, strength: 1.0 };
        masked.add_stroke(freeze);
        assert!(masked.freeze_mask(101, 81).iter().any(|&v| v > 0 && v < 255));
        masked.add_stroke(BrushStroke { kind: BrushKind::Thaw, ..freeze });
        assert!(masked.freeze_mask(101, 81).iter().all(|&v| v == 0));
        let push = Push { from: freeze.center, to: [0.52, 0.45], radius: 0.32, strength: 0.8 };
        masked.push(push);
        plain.push(push);
        assert_eq!(apply(&img, &masked).unwrap().data, apply(&img, &plain).unwrap().data);
    }

    #[test]
    fn freeze_is_local_non_retroactive_and_survives_project_roundtrip() {
        let img = grid(101, 81);
        let center = 40 * 101 + 50;
        let push = Push { from: [0.5, 0.5], to: [0.6, 0.5], radius: 0.48, strength: 1.0 };
        let freeze = BrushStroke { kind: BrushKind::Freeze, center: [0.5, 0.5], radius: 0.1, strength: 1.0 };
        let mut lq = Liquify::default();
        lq.add_stroke(freeze);
        assert!(apply(&img, &lq).is_none());
        assert_eq!(lq.freeze_mask(101, 81)[center], 255);
        lq.push(push);
        let protected = apply(&img, &lq).unwrap();
        assert_eq!(protected.get(center), img.get(center));
        assert_ne!(protected.get(center + 20), img.get(center + 20));
        lq.clear_freeze();
        assert!(!lq.has_freeze());
        assert_eq!(apply(&img, &lq).unwrap().data, protected.data);
        lq.push(push);
        let moved = apply(&img, &lq).unwrap();
        assert_ne!(moved.get(center), img.get(center));
        lq.add_stroke(freeze);
        for kind in [BrushKind::Pinch, BrushKind::Bloat, BrushKind::Restore] {
            lq.add_stroke(BrushStroke { kind, center: [0.53, 0.5], radius: 0.25, ..freeze });
            assert_eq!(apply(&img, &lq).unwrap().get(center), moved.get(center));
        }
        lq.add_stroke(BrushStroke { kind: BrushKind::Thaw, radius: 0.02, ..freeze });
        let mask = lq.freeze_mask(101, 81);
        assert_eq!(mask[center], 0);
        assert_eq!(mask[center + 6], 255);
        lq.push(push);
        assert_ne!(apply(&img, &lq).unwrap().get(center), moved.get(center));
        lq.undo();
        assert_eq!(apply(&img, &lq).unwrap().get(center), moved.get(center));
        let project = crate::project::Project { liquify: lq.clone(), ..Default::default() };
        let reloaded: crate::project::Project = serde_json::from_str(&serde_json::to_string(&project).unwrap()).unwrap();
        assert_eq!(lq, reloaded.liquify);
        lq.clear_warp();
        assert_eq!(lq, Liquify::default());
    }

    #[test]
    fn legacy_json_without_strokes_deserializes_cleanly() {
        let json = r#"{"pushes":[{"from":[0.2,0.3],"to":[0.4,0.3],"radius":0.1,"strength":0.8}]}"#;
        let lq: Liquify = serde_json::from_str(json).unwrap();
        assert_eq!(lq.pushes.len(), 1);
        assert!(lq.strokes.is_empty());
        let roundtrip = serde_json::to_string(&lq).unwrap();
        assert!(!roundtrip.contains("strokes"), "empty strokes should be omitted for backward compatibility");
    }
}
