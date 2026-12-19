//! Hand protection for occlusions. Palm anchors, the oriented crop and the
//! landmark coordinate transform are adapted from OpenCV Zoo's MediaPipe
//! examples mp_palmdet.py and mp_handpose.py (48b10fa505aeb51fbd127fc60a5c660040e823b7).
//! Copyright OpenCV contributors. Apache-2.0, see ../licenses/OpenCV-hands.txt.
//! Only the two published ONNX models are used. Never retain an image or a
//! face/hand descriptor in the document or the preference store.
use crate::{color::smoothstep, image::ImageF, liquify::sample, onnx};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

type Point = [f32; 2];
#[derive(Clone)]
struct Hand {
    points: [Point; 21],
    span: f32,
}

pub fn available() -> bool {
    models().is_some()
}

fn models() -> Option<(PathBuf, PathBuf)> {
    let palm = onnx::find_model(
        "LUMAISLE_PALM",
        &["models/palm_detection_mediapipe_2023feb.onnx"],
        &[],
    )?;
    let pose = onnx::find_model(
        "LUMAISLE_HANDPOSE",
        &["models/handpose_estimation_mediapipe_2023feb.onnx"],
        &[],
    )?;
    Some((palm, pose))
}

fn dist(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn anchor(i: usize) -> Point {
    let (n, k) = if i < 1152 {
        (24, i / 2)
    } else {
        (12, (i - 1152) / 6)
    };
    [(k % n) as f32 + 0.5, (k / n) as f32 + 0.5].map(|v| v * (192. / n as f32))
}

fn output<'a>(
    outputs: &'a [(String, Vec<f32>, Vec<usize>)],
    name: &str,
    size: usize,
) -> Result<&'a [f32], String> {
    let values = outputs
        .iter()
        .find(|(key, values, _)| key == name && values.len() == size)
        .ok_or("手部模型输出不匹配")?;
    if values.1.iter().any(|v| !v.is_finite()) {
        return Err("手部模型输出无效".into());
    }
    Ok(&values.1)
}

fn pixel(image: &ImageF, x: f32, y: f32) -> [f32; 3] {
    if x < 0. || y < 0. || x >= image.w as f32 || y >= image.h as f32 {
        [0.; 3]
    } else {
        sample(image, x, y)
    }
}

fn predict_pose(img: &ImageF, path: &Path, pts: [Point; 7]) -> Result<Option<Hand>, String> {
    let span = dist(pts[0], pts[2]);
    if span < 5. {
        return Ok(None);
    }
    let [c, s] = [
        (pts[0][1] - pts[2][1]) / span,
        (pts[2][0] - pts[0][0]) / span,
    ];
    let rotate = |[x, y]: Point| [c * x + s * y, -s * x + c * y];
    let invert = |[x, y]: Point| [c * x - s * y, s * x + c * y];
    let mut lo = [f32::INFINITY; 2];
    let mut hi = [f32::NEG_INFINITY; 2];
    for point in pts {
        let p = rotate(point);
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let size = (hi[0] - lo[0]).max(hi[1] - lo[1]) * 3.;
    if !(14.0..=(img.w.max(img.h) as f32 * 2.)).contains(&size) {
        return Ok(None);
    }
    let centre = invert([(lo[0] + hi[0]) * 0.5, lo[1] + (hi[1] - lo[1]) * 0.1]);
    let locate = |x: f32, y: f32| {
        let [u, v] = invert([(x - 112.) * size / 224., (y - 112.) * size / 224.]);
        [u + centre[0], v + centre[1]]
    };
    let mut data = Vec::with_capacity(224 * 224 * 3);
    for y in 0..224 {
        for x in 0..224 {
            let [u, v] = locate(x as f32, y as f32);
            data.extend(pixel(img, u, v));
        }
    }
    let values = onnx::run(path, [1, 224, 224, 3], data)?;
    if output(&values, "Identity_1", 1)?[0] < 0.75 {
        return Ok(None);
    }
    let landmarks = output(&values, "Identity", 63)?;
    let points = std::array::from_fn(|i| locate(landmarks[3 * i], landmarks[3 * i + 1]));
    let width = dist(points[5], points[17]);
    let length = dist(points[0], points[9]);
    if width < 5. || length < 6. || dist(points[0], pts[0]) > size * 0.35 || length > size * 0.86 {
        return Ok(None);
    }
    Ok(Some(Hand {
        points,
        span: width.max(length * 0.68),
    }))
}

fn predict(img: &ImageF, area: [f32; 4], palm: &Path, pose: &Path) -> Result<Vec<Hand>, String> {
    let [l, t, w, h] = area;
    let side = w.max(h);
    if w < 32. || h < 32. {
        return Ok(Vec::new());
    }
    let s = side / 192.;
    let left = (192. - (w / s).floor()).max(0.) * 0.5;
    let top = (192. - (h / s).floor()).max(0.) * 0.5;
    let map = |x: f32, y: f32| [l + (x - left.floor()) * s, t + (y - top.floor()) * s];
    let mut input = Vec::with_capacity(192 * 192 * 3);
    for y in 0..192 {
        for x in 0..192 {
            let [u, v] = map(x as f32, y as f32);
            let px = if u < l || v < t || u >= l + w || v >= t + h {
                [0.; 3]
            } else {
                pixel(img, u, v)
            };
            input.extend(px);
        }
    }
    let values = onnx::run(palm, [1, 192, 192, 3], input)?;
    let offsets = output(&values, "Identity", 2016 * 18)?;
    let logits = output(&values, "Identity_1", 2016)?;
    let mut ids = (0..2016).filter(|&i| logits[i] > -0.16).collect::<Vec<_>>();
    ids.sort_by(|&a, &b| logits[b].total_cmp(&logits[a]));
    let mut centres = vec![];
    let mut hands = vec![];
    for idx in ids {
        let [ax, ay] = anchor(idx);
        let g = &offsets[idx * 18..idx * 18 + 18];
        let centre = map(g[0] + ax, g[1] + ay);
        let size = g[2].hypot(g[3]) * s;
        if size < 10.
            || centres
                .iter()
                .any(|&other| dist(centre, other) < size * 0.41)
        {
            continue;
        }
        centres.push(centre);
        let pts = std::array::from_fn(|n| map(ax + g[4 + n * 2], ay + g[5 + n * 2]));
        if let Some(hand) = predict_pose(img, pose, pts)? {
            hands.push(hand);
        }
        if centres.len() >= 6 || hands.len() >= 4 {
            break;
        }
    }
    Ok(hands)
}

fn capsule(p: Point, a: Point, b: Point, r: f32) -> f32 {
    let [u, v] = [b[0] - a[0], b[1] - a[1]];
    let t = (((p[0] - a[0]) * u + (p[1] - a[1]) * v) / (u * u + v * v).max(1e-5)).clamp(0., 1.);
    let d = dist(p, [a[0] + u * t, a[1] + v * t]);
    1. - smoothstep(0.81 * r, 1.32 * r, d)
}

fn inside(p: Point, landmarks: &[Point; 21]) -> bool {
    let mut inside = false;
    let mut prev = landmarks[0];
    for i in [1, 2, 5, 9, 13, 17, 0] {
        let cur = landmarks[i];
        if (prev[1] > p[1]) != (cur[1] > p[1])
            && p[0] < (cur[0] - prev[0]) * (p[1] - prev[1]) / (cur[1] - prev[1]) + prev[0]
        {
            inside = !inside;
        }
        prev = cur;
    }
    inside
}

impl Hand {
    fn weight(&self, p: Point) -> f32 {
        let points = &self.points;
        if inside(p, points) {
            return 1.;
        }
        let mut high = 0f32;
        for root in [1, 5, 9, 13, 17] {
            let radius = self.span * if root == 1 { 0.18 } else { 0.137 };
            high = high.max(capsule(p, points[0], points[root], 0.19 * self.span));
            for j in 0..3 {
                let a = points[root + j];
                let b = points[root + j + 1];
                let r = radius * (1. - 0.096 * j as f32);
                high = high.max(capsule(p, a, b, r.max(1.)));
            }
        }
        high
    }
}

/// Rasterize at a bounded scale. Feather the silhouette at lookup without
/// filling the gaps between spread fingers. One byte per protection sample.
#[derive(Clone)]
pub(crate) struct Guard {
    masks: Vec<Arc<GuardTile>>,
}
struct GuardTile {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    data: Vec<u8>,
    sx: f32,
    sy: f32,
}
impl Guard {
    pub(crate) fn for_face(img: &ImageF, bbox: [f32; 4]) -> Result<Self, String> {
        let w = img.w as f32;
        let h = img.h as f32;
        let [x, y, bw, bh] = bbox;
        let l = ((x - 1.6 * bw) * w).floor().max(0.);
        let t = ((y - 1.18 * bh) * h).floor().max(0.);
        let r = ((x + 2.35 * bw) * w).floor().min(w);
        let b = ((y + 2.36 * bh) * h).floor().min(h);
        Self::detect(img, [l, t, r - l, b - t])
    }
    pub(crate) fn all(img: &ImageF) -> Result<Self, String> {
        Self::detect(img, [0., 0., img.w as f32, img.h as f32])
    }
    fn detect(img: &ImageF, area: [f32; 4]) -> Result<Self, String> {
        let Some((palm, pose)) = models() else {
            return Ok(Self { masks: vec![] });
        };
        let hands = predict(img, area, &palm, &pose)?;
        Ok(Self {
            masks: hands
                .into_iter()
                .filter_map(|hand| GuardTile::make(&hand, img).map(Arc::new))
                .collect(),
        })
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.masks.is_empty()
    }
    pub(crate) fn visibility(&self, x: usize, y: usize) -> f32 {
        self.masks
            .iter()
            .map(|tile| tile.at(x, y))
            .fold(1., f32::min)
    }
}
impl GuardTile {
    fn make(hand: &Hand, img: &ImageF) -> Option<Self> {
        let pad = hand.span * 0.28 + 3.;
        let lo = |axis: usize| {
            (hand
                .points
                .iter()
                .map(|p| p[axis])
                .fold(f32::INFINITY, f32::min)
                - pad)
                .floor() as usize
        };
        let hi = |axis: usize, n: usize| {
            ((hand
                .points
                .iter()
                .map(|p| p[axis])
                .fold(f32::NEG_INFINITY, f32::max)
                + pad)
                .ceil() as usize)
                .min(n)
        };
        let left = lo(0);
        let top = lo(1);
        let w = hi(0, img.w).checked_sub(left)?;
        let h = hi(1, img.h).checked_sub(top)?;
        if w < 2 || h < 2 {
            return None;
        }
        let scale = (448. / w.max(h) as f32).min(1.);
        let width = (w as f32 * scale).ceil() as usize;
        let height = (h as f32 * scale).ceil() as usize;
        let (sx, sy) = (width as f32 / w as f32, height as f32 / h as f32);
        let data = (0..width * height)
            .map(|n| {
                let x = left as f32 + ((n % width) as f32 + 0.5) / sx;
                let y = top as f32 + ((n / width) as f32 + 0.5) / sy;
                (255. * hand.weight([x, y])).round() as u8
            })
            .collect();
        Some(Self {
            left,
            top,
            width,
            height,
            data,
            sx,
            sy,
        })
    }
    fn at(&self, x: usize, y: usize) -> f32 {
        if x < self.left || y < self.top {
            return 1.;
        }
        let u = (((x - self.left) as f32 + 0.5) * self.sx) as usize;
        let v = (((y - self.top) as f32 + 0.5) * self.sy) as usize;
        if u >= self.width || v >= self.height {
            return 1.;
        }
        1. - self.data[v * self.width + u] as f32 / 255.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn palm_grid_matches_two_heads() {
        assert_eq!(anchor(0), [4., 4.]);
        assert_eq!(anchor(1151), [188., 188.]);
        assert_eq!(anchor(1152), [8., 8.]);
        assert_eq!(anchor(2015), [184., 184.]);
    }
    #[test]
    fn gaps_between_fingers_are_visible_and_guard_stays_inside_image() {
        let mut points = [[50., 85.]; 21];
        for (i, u) in [(1, 6.), (5, 20.), (9, 42.), (13, 64.), (17, 86.)] {
            for j in 0..4 {
                points[i + j] = [u, 56. - j as f32 * 15.];
            }
        }
        let hand = Hand { points, span: 45. };
        let tile = GuardTile::make(&hand, &ImageF::new(100, 100)).unwrap();
        assert_eq!(tile.at(42, 12), 0.);
        assert!(tile.at(53, 12) > 0.95);
        assert_eq!(tile.at(51, 63), 0.);
        assert_eq!(tile.at(99, 99), 1.);
    }
}
