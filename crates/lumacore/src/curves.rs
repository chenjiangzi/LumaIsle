//! Tone curves (group 16): parametric sliders and control-point splines.
use crate::image::{clamp01, clamp255, ImageF};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Natural cubic spline tangents solved once via Thomas tridiagonal algorithm.
/// Uses stack storage for `n <= 16` (zero heap allocations for HSL and typical curves).
fn solve_tangents(xs: &[f32], ys: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let n = xs.len();
    let h: Vec<f32> = (0..n - 1).map(|i| (xs[i + 1] - xs[i]).max(1e-6)).collect();
    let slope: Vec<f32> = (0..n - 1).map(|i| (ys[i + 1] - ys[i]) / h[i]).collect();
    let mut tang = vec![0.0f32; n];
    if n == 2 {
        tang[0] = slope[0];
        tang[1] = slope[0];
    } else {
        let mut sub = vec![0.0f32; n];
        let mut diag = vec![1.0f32; n];
        let mut sup = vec![0.0f32; n];
        let mut rhs = vec![0.0f32; n];
        for k in 1..n - 1 {
            sub[k] = h[k - 1];
            diag[k] = 2.0 * (h[k - 1] + h[k]);
            sup[k] = h[k];
            rhs[k] = 6.0 * (slope[k] - slope[k - 1]);
        }
        for k in 2..n - 1 {
            let f = sub[k] / diag[k - 1];
            diag[k] -= f * sup[k - 1];
            rhs[k] -= f * rhs[k - 1];
        }
        let mut m2 = vec![0.0f32; n];
        for k in (1..n - 1).rev() {
            m2[k] = (rhs[k] - sup[k] * m2[k + 1]) / diag[k];
        }
        tang[0] = slope[0] - h[0] * (2.0 * m2[0] + m2[1]) / 6.0;
        tang[n - 1] = slope[n - 2] + h[n - 2] * (m2[n - 2] + 2.0 * m2[n - 1]) / 6.0;
        for k in 1..n - 1 {
            tang[k] = slope[k - 1] + h[k - 1] * (m2[k - 1] + 2.0 * m2[k]) / 6.0;
        }
    }
    (h, tang)
}

#[inline]
fn eval_hermite(ys: &[f32], h: &[f32], tang: &[f32], i: usize, t: f32) -> f32 {
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * ys[i]
        + (t3 - 2.0 * t2 + t) * h[i] * tang[i]
        + (-2.0 * t3 + 3.0 * t2) * ys[i + 1]
        + (t3 - t2) * h[i] * tang[i + 1]
}

/// Evaluates a natural cubic spline at integer points `0..count` in a single O(n + count) pass
/// (solving the tridiagonal system ONCE instead of `count` times).
pub fn natural_spline_table(xs: &[f32], ys: &[f32], count: usize) -> Vec<f32> {
    let n = xs.len();
    if n == 0 {
        return vec![0.0; count];
    }
    if n == 1 {
        return vec![ys[0]; count];
    }
    // Fast zero-heap path for n <= 16 (covers all HSL 10-knot splines and standard curve editors).
    if n <= 16 {
        let mut h = [0.0f32; 16];
        let mut inv_h = [0.0f32; 16];
        let mut slope = [0.0f32; 16];
        let mut tang = [0.0f32; 16];
        for i in 0..n - 1 {
            h[i] = (xs[i + 1] - xs[i]).max(1e-6);
            inv_h[i] = 1.0 / h[i];
            slope[i] = (ys[i + 1] - ys[i]) * inv_h[i];
        }
        if n == 2 {
            tang[0] = slope[0];
            tang[1] = slope[0];
        } else {
            let mut sub = [0.0f32; 16];
            let mut diag = [1.0f32; 16];
            let mut sup = [0.0f32; 16];
            let mut rhs = [0.0f32; 16];
            let mut m2 = [0.0f32; 16];
            for k in 1..n - 1 {
                sub[k] = h[k - 1];
                diag[k] = 2.0 * (h[k - 1] + h[k]);
                sup[k] = h[k];
                rhs[k] = 6.0 * (slope[k] - slope[k - 1]);
            }
            for k in 2..n - 1 {
                let f = sub[k] / diag[k - 1];
                diag[k] -= f * sup[k - 1];
                rhs[k] -= f * rhs[k - 1];
            }
            for k in (1..n - 1).rev() {
                m2[k] = (rhs[k] - sup[k] * m2[k + 1]) / diag[k];
            }
            tang[0] = slope[0] - h[0] * (2.0 * m2[0] + m2[1]) * (1.0 / 6.0);
            tang[n - 1] = slope[n - 2] + h[n - 2] * (m2[n - 2] + 2.0 * m2[n - 1]) * (1.0 / 6.0);
            for k in 1..n - 1 {
                tang[k] = slope[k - 1] + h[k - 1] * (m2[k - 1] + 2.0 * m2[k]) * (1.0 / 6.0);
            }
        }
        let mut out = vec![0.0f32; count];
        let mut i = 0usize;
        for (xi, dst) in out.iter_mut().enumerate() {
            let x = xi as f32;
            *dst = if x <= xs[0] {
                ys[0]
            } else if x >= xs[n - 1] {
                ys[n - 1]
            } else {
                while i + 1 < n - 1 && x >= xs[i + 1] {
                    i += 1;
                }
                eval_hermite(ys, &h[..n - 1], &tang[..n], i, (x - xs[i]) * inv_h[i])
            };
        }
        return out;
    }
    let (h, tang) = solve_tangents(xs, ys);
    let mut out = Vec::with_capacity(count);
    let mut i = 0usize;
    for xi in 0..count {
        let x = xi as f32;
        if x <= xs[0] {
            out.push(ys[0]);
        } else if x >= xs[n - 1] {
            out.push(ys[n - 1]);
        } else {
            while i + 1 < n - 1 && x >= xs[i + 1] {
                i += 1;
            }
            out.push(eval_hermite(ys, &h, &tang, i, (x - xs[i]) / h[i]));
        }
    }
    out
}

/// Natural cubic spline through (x, y) knots, evaluated at `x`; flat outside the knot range.
pub fn natural_spline(xs: &[f32], ys: &[f32], x: f32) -> f32 {
    let n = xs.len();
    if n == 0 {
        return 0.0;
    }
    if n == 1 || x <= xs[0] {
        return ys[0];
    }
    if x >= xs[n - 1] {
        return ys[n - 1];
    }
    let (h, tang) = solve_tangents(xs, ys);
    let mut i = n - 2;
    for k in 0..n - 1 {
        if x < xs[k + 1] {
            i = k;
            break;
        }
    }
    eval_hermite(ys, &h, &tang, i, (x - xs[i]) / h[i])
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum CurveMode {
    #[default]
    Parametric,
    Point,
}

pub const IDENTITY_POINTS: [[f32; 2]; 2] = [[0.0, 0.0], [255.0, 255.0]];

/// Curve panel state; control points are in the 0..255 scale.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Curves {
    pub mode: CurveMode,
    pub highlights: f32,
    pub lights: f32,
    pub darks: f32,
    pub shadows: f32,
    pub rgb: Vec<[f32; 2]>,
    pub red: Vec<[f32; 2]>,
    pub green: Vec<[f32; 2]>,
    pub blue: Vec<[f32; 2]>,
}

impl Default for Curves {
    fn default() -> Self {
        Self {
            mode: CurveMode::Parametric,
            highlights: 0.0,
            lights: 0.0,
            darks: 0.0,
            shadows: 0.0,
            rgb: IDENTITY_POINTS.to_vec(),
            red: IDENTITY_POINTS.to_vec(),
            green: IDENTITY_POINTS.to_vec(),
            blue: IDENTITY_POINTS.to_vec(),
        }
    }
}

impl Curves {
    /// True when every slider is zero and every point list is the default pair; the
    /// interface mode does not matter because all layers always compose.
    pub fn is_identity(&self) -> bool {
        let d = Curves::default();
        self.highlights == 0.0
            && self.lights == 0.0
            && self.darks == 0.0
            && self.shadows == 0.0
            && self.rgb == d.rgb
            && self.red == d.red
            && self.green == d.green
            && self.blue == d.blue
    }

    /// The four 256-entry tables of the curve shader: master, red, green, blue, whole
    /// numbers on the 0..255 scale. Like the original: master[i] = point(rgb)[round(parametric[i])].
    pub fn luts(&self) -> Option<[Vec<f32>; 4]> {
        if self.is_identity() {
            return None;
        }
        let para = parametric_values(self);
        let point = spline_values(&self.rgb);
        let finalise = |v: Vec<f32>| -> Vec<f32> { v.into_iter().map(|x| x.round().clamp(0.0, 255.0)).collect() };
        let master = (0..256).map(|i| point[para[i].round().clamp(0.0, 255.0) as usize]).collect();
        Some([finalise(master), finalise(spline_values(&self.red)), finalise(spline_values(&self.green)), finalise(spline_values(&self.blue))])
    }
}

impl Curves {
    /// Parametric sliders as a 256-entry table (not rounded), shadows to highlights.
    pub fn parametric(&self) -> Vec<f32> {
        parametric_values(self)
    }
}

/// Parametric sliders as a 256-entry table (not rounded), shadows to highlights.
fn parametric_values(c: &Curves) -> Vec<f32> {
    // (slider value, region start, region end, upper half)
    let para: [(f32, f32, f32, bool); 4] = [(c.shadows, 0.0, 128.0, false), (c.darks, 0.0, 192.0, false), (c.lights, 64.0, 255.0, true), (c.highlights, 128.0, 255.0, true)];
    let mut out = vec![0.0f32; 256];
    for (x, o) in out.iter_mut().enumerate() {
        let mut delta = 0.0;
        for &(v, a, b, upper) in &para {
            if v == 0.0 {
                continue;
            }
            let t = (x as f32 - a) / (b - a);
            if t <= 0.0 || t >= 1.0 {
                continue;
            }
            let w = if upper { (std::f32::consts::PI * t / 2.0).sin() } else { (std::f32::consts::PI * t / 2.0).cos() };
            delta += v * 0.4 * 4.0 * (if upper { 1.0 - t } else { t }) * w * w;
        }
        *o = (x as f32 + delta).clamp(0.0, 255.0);
    }
    out
}

/// Control points evaluated at 0..255 as floating point values (clamped to 0..255).
pub fn spline_values(points: &[[f32; 2]]) -> Vec<f32> {
    if points.len() <= 16 {
        let mut pts = [[0.0f32; 2]; 16];
        let mut m = 0usize;
        for q in points {
            if q[0].is_finite() && q[1].is_finite() {
                pts[m] = [q[0].clamp(0.0, 255.0), q[1].clamp(0.0, 255.0)];
                m += 1;
            }
        }
        if m == 0 {
            pts[0] = IDENTITY_POINTS[0];
            pts[1] = IDENTITY_POINTS[1];
            m = 2;
        }
        // Insertion sort on small stack array (<= 16 elements).
        for i in 1..m {
            let key = pts[i];
            let mut j = i;
            while j > 0 && pts[j - 1][0].total_cmp(&key[0]) == std::cmp::Ordering::Greater {
                pts[j] = pts[j - 1];
                j -= 1;
            }
            pts[j] = key;
        }
        if m < 2 {
            pts[m] = [255.0, 255.0];
            m += 1;
        }
        let mut xs = [0.0f32; 16];
        let mut ys = [0.0f32; 16];
        let mut k = 0usize;
        for q in &pts[..m] {
            if k > 0 && xs[k - 1] == q[0] {
                ys[k - 1] = q[1];
            } else {
                xs[k] = q[0];
                ys[k] = q[1];
                k += 1;
            }
        }
        let mut out = natural_spline_table(&xs[..k], &ys[..k], 256);
        for v in &mut out {
            *v = v.clamp(0.0, 255.0);
        }
        return out;
    }
    let mut pts: Vec<[f32; 2]> = points
        .iter()
        .filter(|p| p[0].is_finite() && p[1].is_finite())
        .map(|p| [p[0].clamp(0.0, 255.0), p[1].clamp(0.0, 255.0)])
        .collect();
    if pts.is_empty() {
        pts = IDENTITY_POINTS.to_vec();
    }
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
    if pts.len() < 2 {
        pts.push([255.0, 255.0]);
    }
    let mut p: Vec<[f32; 2]> = Vec::with_capacity(pts.len());
    for q in pts {
        if p.last().map_or(false, |l| l[0] == q[0]) {
            *p.last_mut().unwrap() = q;
        } else {
            p.push(q);
        }
    }
    let (xs, ys): (Vec<f32>, Vec<f32>) = p.iter().map(|q| (q[0], q[1])).unzip();
    let mut out = natural_spline_table(&xs, &ys, 256);
    for v in &mut out {
        *v = v.clamp(0.0, 255.0);
    }
    out
}

/// Control points as the shader receives them: whole numbers on the 0..255 scale.
pub fn spline_lut(points: &[[f32; 2]]) -> Vec<f32> {
    spline_values(points).into_iter().map(|v| v.round()).collect()
}

/// Precomposes the 4 curve LUTs (master -> R/G/B) into 3 clamped [0, 1] tables.
pub fn compose_luts(luts: &[Vec<f32>; 4]) -> Option<[[f32; 256]; 3]> {
    let lut_len = luts[0].len().min(256);
    if lut_len == 0 {
        return None;
    }
    let mut composed = [[0.0f32; 256]; 3];
    for i in 0..256 {
        let m = luts[0][i.min(lut_len - 1)];
        let r1 = if m.is_finite() { m.clamp(0.0, 255.0) as usize } else { 0 };
        for c in 0..3 {
            let ch = &luts[1 + c];
            let v = ch.get(r1.min(ch.len().saturating_sub(1))).copied().unwrap_or(r1 as f32);
            composed[c][i] = clamp01(v / 255.0);
        }
    }
    Some(composed)
}

/// Apply the four tables exactly like the curve shader (rounding to integers between tables).
pub fn apply(img: &ImageF, luts: &[Vec<f32>; 4]) -> ImageF {
    let Some(composed) = compose_luts(luts) else { return img.clone() };
    let mut out = img.clone();
    out.par_px_mut().for_each(|p| {
        p[0] = composed[0][clamp255(p[0]) as usize];
        p[1] = composed[1][clamp255(p[1]) as usize];
        p[2] = composed[2][clamp255(p[2]) as usize];
    });
    out
}

pub fn process(img: &ImageF, c: &Curves) -> Option<ImageF> {
    c.luts().map(|l| apply(img, &l))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_points_give_identity_lut() {
        let l = spline_lut(&IDENTITY_POINTS);
        for x in 0..256 {
            assert_eq!(l[x], x as f32);
        }
    }

    #[test]
    fn spline_passes_through_knots() {
        let xs = [0.0, 15.0, 30.0, 45.0, 75.0, 90.0, 120.0, 145.0, 165.0, 180.0];
        let ys = [0.0, 0.0, 10.0, 4.0, -6.0, 0.0, 12.0, 8.0, 2.0, 0.0];
        for (i, &x) in xs.iter().enumerate() {
            assert!((natural_spline(&xs, &ys, x) - ys[i]).abs() < 1e-3, "knot {i}");
        }
    }

    #[test]
    fn parametric_lut_lights_only_touched_above_64() {
        let c = Curves { lights: 100.0, ..Default::default() };
        let l = c.luts().unwrap();
        for x in 0..64 {
            assert_eq!(l[0][x], x as f32);
        }
        assert!(l[0][160] > 160.0 && l[0][255] == 255.0);
    }

    #[test]
    fn parametric_never_exceeds_range() {
        let c = Curves { highlights: 100.0, lights: 100.0, darks: 100.0, shadows: 100.0, ..Default::default() };
        let l = c.luts().unwrap();
        assert!(l[0].iter().all(|&v| (0.0..=255.0).contains(&v)));
    }

    #[test]
    fn point_curve_brightens() {
        let c = Curves { mode: CurveMode::Point, rgb: vec![[0.0, 0.0], [128.0, 160.0], [255.0, 255.0]], ..Default::default() };
        let img = ImageF::from_vec(8, 8, vec![0.5; 8 * 8 * 3]);
        let out = process(&img, &c).unwrap();
        let v = out.get(0)[0];
        assert!(v > 0.55 && v < 0.7, "{v}");
    }
}
