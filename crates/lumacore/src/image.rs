//! Float RGB image buffer plus the generic filters the engine is built on.
//!
//! Storage is interleaved RGB with `w * h * 3` values. Unless a stage says otherwise the
//! values are sRGB-encoded and lie in 0..1, the same convention the original renderer uses
//! for its 8-bit textures.
use rayon::prelude::*;

#[derive(Clone, Debug)]
pub struct ImageF {
    pub w: usize,
    pub h: usize,
    pub data: Vec<f32>,
}

/// The same rounding must be used by the export estimate and the actual resize.
pub fn fit_dimensions(w: usize, h: usize, max_edge: usize) -> (usize, usize) {
    let long = w.max(h);
    if long <= max_edge { return (w, h); }
    let scale = max_edge as f64 / long as f64;
    let fit = |v: usize| ((v as f64 * scale).round() as usize).max(1);
    (fit(w), fit(h))
}

impl ImageF {
    pub fn new(w: usize, h: usize) -> Self {
        let len = w.checked_mul(h).and_then(|n| n.checked_mul(3)).expect("image dimensions overflow");
        Self { w, h, data: vec![0.0; len] }
    }

    pub fn from_vec(w: usize, h: usize, data: Vec<f32>) -> Self {
        assert_eq!(data.len(), w * h * 3, "buffer size does not match dimensions");
        Self { w, h, data }
    }

    #[inline]
    pub fn n(&self) -> usize {
        self.w * self.h
    }

    #[inline]
    pub fn get(&self, i: usize) -> [f32; 3] {
        let p = i * 3;
        [self.data[p], self.data[p + 1], self.data[p + 2]]
    }

    #[inline]
    pub fn set(&mut self, i: usize, c: [f32; 3]) {
        let p = i * 3;
        self.data[p] = c[0];
        self.data[p + 1] = c[1];
        self.data[p + 2] = c[2];
    }

    #[inline]
    pub fn row(&self, y: usize) -> &[f32] {
        &self.data[y * self.w * 3..(y + 1) * self.w * 3]
    }

    pub fn par_rows(&self) -> rayon::slice::Chunks<'_, f32> {
        self.data.par_chunks(self.w * 3)
    }

    pub fn par_rows_mut(&mut self) -> rayon::slice::ChunksMut<'_, f32> {
        self.data.par_chunks_mut(self.w * 3)
    }

    pub fn par_px(&self) -> rayon::slice::ChunksExact<'_, f32> {
        self.data.par_chunks_exact(3)
    }

    pub fn par_px_mut(&mut self) -> rayon::slice::ChunksExactMut<'_, f32> {
        self.data.par_chunks_exact_mut(3)
    }

    pub fn crop(&self, x: usize, y: usize, w: usize, h: usize) -> ImageF {
        assert!(x + w <= self.w && y + h <= self.h, "crop outside image");
        let mut out = ImageF::new(w, h);
        out.par_rows_mut().enumerate().for_each(|(j, dst)| {
            let start = ((y + j) * self.w + x) * 3;
            let src = &self.data[start..start + w * 3];
            dst.copy_from_slice(src);
        });
        out
    }

    /// Scale so that the long edge is at most `max_edge` (never upscales).
    pub fn fit_within(&self, max_edge: usize) -> ImageF {
        let (w, h) = fit_dimensions(self.w, self.h, max_edge);
        self.resize(w, h)
    }

    /// Resize with a scale-aware triangle filter; big reductions go through halving steps.
    pub fn resize(&self, w: usize, h: usize) -> ImageF {
        assert!(w > 0 && h > 0);
        if w == self.w && h == self.h {
            return self.clone();
        }
        if self.w >= w * 3 && self.h >= h * 3 {
            return self.halve().resize(w, h);
        }
        let tmp = resample_axis(self, w, true);
        resample_axis(&tmp, h, false)
    }

    /// Average 2x2 blocks (odd edges replicate their last row/column).
    pub fn halve(&self) -> ImageF {
        if self.w == 0 || self.h == 0 {
            return self.clone();
        }
        let w = (self.w + 1) / 2;
        let h = (self.h + 1) / 2;
        let (sw, sh) = (self.w, self.h);
        let mut out = ImageF::new(w, h);
        out.par_rows_mut().enumerate().for_each(|(y, dst)| {
            let y0 = y * 2;
            let y1 = (y0 + 1).min(sh - 1);
            let r0 = &self.data[y0 * sw * 3..(y0 + 1) * sw * 3];
            let r1 = &self.data[y1 * sw * 3..(y1 + 1) * sw * 3];
            for x in 0..w {
                let x0 = x * 2;
                let x1 = (x0 + 1).min(sw - 1);
                for c in 0..3 {
                    dst[x * 3 + c] = 0.25 * (r0[x0 * 3 + c] + r0[x1 * 3 + c] + r1[x0 * 3 + c] + r1[x1 * 3 + c]);
                }
            }
        });
        out
    }

    /// Parallel clone avoiding single-threaded zero-fill / memcpy on large buffers.
    pub(crate) fn clone_par(&self) -> ImageF {
        let data: Vec<f32> = self.data.par_iter().copied().collect();
        ImageF { w: self.w, h: self.h, data }
    }

    pub fn to_u8(&self) -> Vec<u8> {
        self.data.par_iter().map(|&v| clamp255(v) as u8).collect()
    }

    pub fn to_u16(&self) -> Vec<u16> {
        self.data.par_iter().map(|&v| (clamp01(v) * 65535.0 + 0.5) as u16).collect()
    }

    pub fn from_u8(w: usize, h: usize, rgb: &[u8]) -> ImageF {
        assert_eq!(rgb.len(), w * h * 3);
        const INV_255: f32 = 1.0 / 255.0;
        let data: Vec<f32> = rgb.par_iter().map(|&v| v as f32 * INV_255).collect();
        ImageF::from_vec(w, h, data)
    }

    pub fn from_u16(w: usize, h: usize, rgb: &[u16]) -> ImageF {
        assert_eq!(rgb.len(), w * h * 3);
        const INV_65535: f32 = 1.0 / 65535.0;
        let data: Vec<f32> = rgb.par_iter().map(|&v| v as f32 * INV_65535).collect();
        ImageF::from_vec(w, h, data)
    }

    /// Clamp every channel into 0..1.
    pub fn clamp01(&mut self) {
        self.data.par_iter_mut().for_each(|v| *v = clamp01(*v));
    }

    pub fn luma(&self, weights: [f32; 3]) -> Vec<f32> {
        self.par_px().map(|p| p[0] * weights[0] + p[1] * weights[1] + p[2] * weights[2]).collect()
    }
}

#[inline]
pub fn clamp01(v: f32) -> f32 {
    if v.is_nan() { 0.0 } else if v < 0.0 { 0.0 } else if v > 1.0 { 1.0 } else { v }
}

#[inline]
pub fn clamp255(v: f32) -> i32 {
    (clamp01(v) * 255.0 + 0.5) as i32
}

struct Axis {
    starts: Vec<i64>,
    w: Vec<f32>,
    taps: usize,
}

fn axis(n_in: usize, n_out: usize) -> Axis {
    let scale = n_in as f64 / n_out as f64;
    let support = scale.max(1.0);
    let taps = (support * 2.0 + 1.0).ceil() as usize;
    let mut a = Axis { starts: Vec::with_capacity(n_out), w: vec![0.0; n_out * taps], taps };
    for i in 0..n_out {
        let c = (i as f64 + 0.5) * scale - 0.5;
        let start = (c - support).floor() as i64;
        let mut sum = 0.0f32;
        for t in 0..taps {
            let x = start + t as i64;
            let mut wt = 0.0;
            if x >= 0 && (x as usize) < n_in {
                wt = (1.0 - (x as f64 - c).abs() / support).max(0.0) as f32;
            }
            a.w[i * taps + t] = wt;
            sum += wt;
        }
        if sum > 0.0 {
            for t in 0..taps {
                a.w[i * taps + t] /= sum;
            }
        } else {
            let nx = (c.round() as i64).clamp(0, n_in as i64 - 1);
            a.w[i * taps + (nx - start) as usize] = 1.0;
        }
        a.starts.push(start);
    }
    a
}

fn resample_axis(src: &ImageF, n_out: usize, horizontal: bool) -> ImageF {
    let (w, h) = if horizontal { (n_out, src.h) } else { (src.w, n_out) };
    let mut out = ImageF::new(w, h);
    let n_in = if horizontal { src.w } else { src.h };
    let ax = axis(n_in, n_out);
    let taps = ax.taps;
    if horizontal {
        src.par_rows().zip(out.par_rows_mut()).for_each(|(s, d)| {
            for (i, px) in d.chunks_exact_mut(3).enumerate() {
                let st = ax.starts[i];
                let mut acc = [0.0f32; 3];
                for t in 0..taps {
                    let wt = ax.w[i * taps + t];
                    if wt != 0.0 {
                        let x = (st + t as i64) as usize;
                        acc[0] += wt * s[x * 3];
                        acc[1] += wt * s[x * 3 + 1];
                        acc[2] += wt * s[x * 3 + 2];
                    }
                }
                px.copy_from_slice(&acc);
            }
        });
    } else {
        out.par_rows_mut().enumerate().for_each(|(y, d)| {
            vertical_row(src, &ax, y, d);
        });
    }
    out
}

fn vertical_row(src: &ImageF, ax: &Axis, y: usize, dst: &mut [f32]) {
    let st = ax.starts[y];
    dst.fill(0.0);
    for t in 0..ax.taps {
        let wt = ax.w[y * ax.taps + t];
        if wt != 0.0 {
            let sy = (st + t as i64) as usize;
            for (acc, v) in dst.iter_mut().zip(src.row(sy)) {
                *acc += wt * v;
            }
        }
    }
}

/// The final vertical pass borrows per-worker scratch instead of an entire RGB frame.
pub(crate) struct FilterRows {
    src: ImageF,
    vertical: VerticalPass,
}

enum VerticalPass {
    Ready,
    Resize(Axis),
    Gaussian(Vec<f32>),
}

impl FilterRows {
    pub(crate) fn full(src: ImageF) -> Self {
        Self { src, vertical: VerticalPass::Ready }
    }

    /// Only for final equal-size or upsizing steps; downsizing would need the
    /// same halving policy as ImageF::resize.
    pub(crate) fn upscale(src: ImageF, w: usize, h: usize) -> Self {
        assert!(w >= src.w && h >= src.h);
        if (w, h) == (src.w, src.h) {
            return Self::full(src);
        }
        let vertical = VerticalPass::Resize(axis(src.h, h));
        let src = resample_axis(&src, w, true);
        Self { src, vertical }
    }

    pub(crate) fn row<'a>(&'a self, y: usize, scratch: &'a mut Vec<f32>) -> &'a [f32] {
        match &self.vertical {
            VerticalPass::Ready => return self.src.row(y),
            VerticalPass::Resize(axis) => {
                scratch.resize(self.src.w * 3, 0.0);
                vertical_row(&self.src, axis, y, scratch);
            }
            VerticalPass::Gaussian(ker) => {
                scratch.resize(self.src.w * 3, 0.0);
                gaussian_row(&self.src, ker, y, scratch);
            }
        }
        scratch
    }
}

pub(crate) fn gaussian_rows(img: &ImageF, sigma: f32) -> FilterRows {
    if !sigma.is_finite() || sigma <= 0.02 || img.w == 0 || img.h == 0 {
        return FilterRows::full(img.clone());
    }
    if sigma > 6.0 {
        let small = img.halve();
        FilterRows::upscale(gaussian(&small, sigma * 0.5), img.w, img.h)
    } else {
        let (src, ker) = gaussian_horizontal(img, sigma);
        FilterRows { src, vertical: VerticalPass::Gaussian(ker) }
    }
}

/// The RGB pyramid's 2x2 downsample with the same edge handling, for masks.
pub(crate) fn halve_plane(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    let nw = (w + 1) / 2;
    let nh = (h + 1) / 2;
    let mut out = vec![0.0; nw * nh];
    out.par_chunks_mut(nw).enumerate().for_each(|(y, row)| {
        let sy = y * 2;
        let sy2 = (sy + 1).min(h - 1);
        let first = &src[sy * w..(sy + 1) * w];
        let last = &src[sy2 * w..(sy2 + 1) * w];
        for (x, v) in row.iter_mut().enumerate() {
            let sx = x * 2;
            let sx2 = (sx + 1).min(w - 1);
            *v = 0.25 * (first[sx] + first[sx2] + last[sx] + last[sx2]);
        }
    });
    out
}

/// Same separable triangle interpolation as RGB resize. The only caller has
/// taken a pyramid step, so here neither axis can downscale.
pub(crate) fn upscale_plane(src: &[f32], w: usize, h: usize, dw: usize, dh: usize) -> Vec<f32> {
    debug_assert!(dw >= w && dh >= h);
    if w == dw && h == dh {
        return src.to_vec();
    }
    let ax = axis(w, dw);
    let mut tmp = vec![0.0; dw * h];
    tmp.par_chunks_mut(dw).zip(src.par_chunks(w)).for_each(|(dst, row)| {
        for (x, v) in dst.iter_mut().enumerate() {
            let mut q = 0.0;
            for t in 0..ax.taps {
                let wt = ax.w[x * ax.taps + t];
                if wt != 0.0 {
                    q += wt * row[(ax.starts[x] + t as i64) as usize];
                }
            }
            *v = q;
        }
    });
    let ay = axis(h, dh);
    let mut out = vec![0.0; dw * dh];
    out.par_chunks_mut(dw).enumerate().for_each(|(y, dst)| {
        for t in 0..ay.taps {
            let wt = ay.w[y * ay.taps + t];
            if wt != 0.0 {
                let sy = (ay.starts[y] + t as i64) as usize;
                for (q, v) in dst.iter_mut().zip(&tmp[sy * dw..(sy + 1) * dw]) {
                    *q += wt * v;
                }
            }
        }
    });
    out
}

/// Separable Gaussian blur with edge clamping. Large sigmas are handled by blurring a
/// reduced copy and scaling back up, which keeps the cost independent of the radius.
pub fn gaussian(img: &ImageF, sigma: f32) -> ImageF {
    if !sigma.is_finite() || sigma <= 0.02 || img.w == 0 || img.h == 0 {
        return img.clone();
    }
    if sigma > 6.0 {
        let small = img.halve();
        return gaussian(&small, sigma * 0.5).resize(img.w, img.h);
    }
    let (tmp, ker) = gaussian_horizontal(img, sigma);
    let mut out = ImageF::new(img.w, img.h);
    out.par_rows_mut().enumerate().for_each(|(y, d)| gaussian_row(&tmp, &ker, y, d));
    out
}

fn gaussian_horizontal(img: &ImageF, sigma: f32) -> (ImageF, Vec<f32>) {
    let r = (sigma * 3.0).ceil() as usize;
    let denom = 2.0 * sigma * sigma;
    let ker: Vec<f32> = (0..=r).map(|i| (-((i * i) as f32) / denom).exp()).collect();
    let sum: f32 = ker[0] + 2.0 * ker[1..].iter().sum::<f32>();
    let ker: Vec<f32> = ker.iter().map(|v| v / sum).collect();
    (ImageF::from_vec(img.w, img.h, conv_rows(img, &ker)), ker)
}

/// Horizontal pass of a symmetric separable kernel: `ker[k]` is the weight at distance k.
fn conv_rows(src: &ImageF, ker: &[f32]) -> Vec<f32> {
    let w = src.w;
    let mut out = vec![0.0f32; src.data.len()];
    out.par_chunks_mut(w * 3).enumerate().for_each(|(y, d)| {
        let s = src.row(y);
        for (o, &v) in d.iter_mut().zip(s) {
            *o = ker[0] * v;
        }
        // Tap-major traversal leaves each component's accumulation order
        // unchanged while the contiguous center segment can auto-vectorize.
        for (k, &wt) in ker.iter().enumerate().skip(1) {
            if 2 * k < w {
                let e = k * 3;
                let end = (w - k) * 3;
                let len = end - e;
                for (j, o) in d[..e].iter_mut().enumerate() {
                    *o += wt * (s[j % 3] + s[j + e]);
                }
                for ((o, &left), &right) in d[e..end].iter_mut().zip(&s[..len]).zip(&s[2 * e..]) {
                    *o += wt * (left + right);
                }
                for (j, o) in d[end..].iter_mut().enumerate() {
                    *o += wt * (s[end + j - e] + s[(w - 1) * 3 + j % 3]);
                }
            } else {
                for (x, px) in d.chunks_exact_mut(3).enumerate() {
                    let left = x.saturating_sub(k) * 3;
                    let right = (x + k).min(w - 1) * 3;
                    for c in 0..3 {
                        px[c] += wt * (s[left + c] + s[right + c]);
                    }
                }
            }
        }
    });
    out
}

fn gaussian_row(src: &ImageF, ker: &[f32], y: usize, d: &mut [f32]) {
    d.fill(0.0);
    for (k, &wt) in ker.iter().enumerate() {
        // Keep the top and bottom additions separate to preserve f32 rounding.
        for sy in [y.saturating_sub(k), (y + k).min(src.h - 1)] {
            for (acc, v) in d.iter_mut().zip(src.row(sy)) {
                *acc += wt * v;
            }
            if k == 0 {
                break;
            }
        }
    }
}

/// True O(1)-per-sample separable box mean with edge clamping (parallel row-band tiled sliding vertical sum).
pub fn box_mean(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    assert_eq!(src.len(), w * h, "box_mean: plane size does not match w x h");
    if r == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let mut tmp = vec![0.0f32; src.len()];
    tmp.par_chunks_mut(w).zip(src.par_chunks(w)).for_each(|(d, s)| box_row(s, d, r));
    let mut out = vec![0.0f32; src.len()];
    let inv_denom = 1.0 / ((2 * r + 1) * (2 * r + 1)) as f32;
    const BAND: usize = 256;
    const TILE: usize = 64;
    let r_i = r as isize;
    let h_max = (h - 1) as isize;
    out.par_chunks_mut(BAND * w).enumerate().for_each(|(bi, band)| {
        let y0 = bi * BAND;
        let rows = band.len() / w;
        let mut acc = [0.0f32; TILE];
        let mut x0 = 0usize;
        while x0 < w {
            let tw = (w - x0).min(TILE);
            acc[..tw].fill(0.0);
            for k in -r_i..=r_i {
                let sy = (y0 as isize + k).clamp(0, h_max) as usize;
                let s = &tmp[sy * w + x0..sy * w + x0 + tw];
                for j in 0..tw {
                    acc[j] += s[j];
                }
            }
            for dy in 0..rows {
                let y = y0 + dy;
                let d = &mut band[dy * w + x0..dy * w + x0 + tw];
                for j in 0..tw {
                    d[j] = acc[j] * inv_denom;
                }
                if dy + 1 < rows {
                    let add_y = (y + r + 1).min(h - 1);
                    let sub_y = (y as isize - r_i).max(0) as usize;
                    let s_add = &tmp[add_y * w + x0..add_y * w + x0 + tw];
                    let s_sub = &tmp[sub_y * w + x0..sub_y * w + x0 + tw];
                    for j in 0..tw {
                        acc[j] += s_add[j] - s_sub[j];
                    }
                }
            }
            x0 += tw;
        }
    });
    out
}

fn box_row(s: &[f32], d: &mut [f32], r: usize) {
    let w = s.len();
    let mut sum = (r + 1) as f32 * s[0];
    for k in 1..=r {
        sum += s[k.min(w - 1)];
    }
    for x in 0..w {
        d[x] = sum;
        let add = s[(x + r + 1).min(w - 1)];
        let sub = s[(x as i64 - r as i64).max(0) as usize];
        sum += add - sub;
    }
}

/// Separable min/max filter (van Herk) on one plane, edge clamped.
pub fn minmax_plane(src: &[f32], w: usize, h: usize, r: usize, take_max: bool) -> Vec<f32> {
    if r == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let mut tmp = vec![0.0f32; src.len()];
    tmp.par_chunks_mut(w).zip(src.par_chunks(w)).for_each(|(d, s)| mm_row(s, d, r, take_max));
    let mut tr = vec![0.0f32; src.len()];
    for y in 0..h {
        for x in 0..w {
            tr[x * h + y] = tmp[y * w + x];
        }
    }
    let mut tr2 = vec![0.0f32; src.len()];
    tr2.par_chunks_mut(h).zip(tr.par_chunks(h)).for_each(|(d, s)| mm_row(s, d, r, take_max));
    let mut out = vec![0.0f32; src.len()];
    out.par_chunks_mut(w).enumerate().for_each(|(y, d)| {
        for (x, v) in d.iter_mut().enumerate() {
            *v = tr2[x * h + y];
        }
    });
    out
}

fn mm_row(s: &[f32], d: &mut [f32], r: usize, take_max: bool) {
    let (n, size, m) = (s.len(), 2 * r + 1, s.len() + 2 * r);
    let pick = |a: f32, b: f32| if take_max { a.max(b) } else { a.min(b) };
    let val = |i: usize| s[(i as i64 - r as i64).clamp(0, n as i64 - 1) as usize];
    let (mut p, mut q) = (vec![0.0f32; m], vec![0.0f32; m]);
    for bstart in (0..m).step_by(size) {
        let bend = (bstart + size).min(m);
        p[bstart] = val(bstart);
        for i in bstart + 1..bend {
            p[i] = pick(p[i - 1], val(i));
        }
        q[bend - 1] = val(bend - 1);
        for i in (bstart..bend - 1).rev() {
            q[i] = pick(q[i + 1], val(i));
        }
    }
    for x in 0..n {
        d[x] = pick(q[x], p[x + 2 * r]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halve_averages() {
        let mut img = ImageF::new(9, 7);
        for i in 0..img.n() {
            img.set(i, [0.2, 0.5, 0.9]);
        }
        let s = img.halve();
        assert_eq!((s.w, s.h), (5, 4));
        for i in 0..s.n() {
            assert!((s.get(i)[1] - 0.5).abs() < 1e-6);
        }
    }

    #[test]
    fn resize_up_then_down_keeps_flat_image() {
        let mut img = ImageF::new(61, 37);
        for i in 0..img.n() {
            img.set(i, [0.25, 0.5, 0.75]);
        }
        let up = img.resize(200, 100);
        assert_eq!((up.w, up.h), (200, 100));
        let back = up.resize(61, 37);
        for i in 0..back.n() {
            let c = back.get(i);
            assert!((c[0] - 0.25).abs() < 1e-5 && (c[2] - 0.75).abs() < 1e-5);
        }
    }

    #[test]
    fn gaussian_preserves_mean() {
        let mut img = ImageF::new(64, 64);
        for i in 0..img.n() {
            img.set(i, [0.8, 0.2, 0.4]);
        }
        img.set(32 * 64 + 32, [1.0, 1.0, 1.0]);
        let b = gaussian(&img, 40.0);
        let mean: f32 = b.data.chunks(3).map(|p| p[0]).sum::<f32>() / b.n() as f32;
        assert!((mean - (0.8 * 4095.0 + 1.0) / 4096.0).abs() < 1e-3);
    }

    #[test]
    fn box_mean_matches_naive() {
        let (w, h, r) = (17, 9, 3);
        let src: Vec<f32> = (0..w * h).map(|i| ((i * 37) % 101) as f32).collect();
        let fast = box_mean(&src, w, h, r);
        for y in 0..h {
            for x in 0..w {
                let mut acc = 0.0;
                for dy in -(r as i64)..=(r as i64) {
                    for dx in -(r as i64)..=(r as i64) {
                        let sx = (x as i64 + dx).clamp(0, w as i64 - 1) as usize;
                        let sy = (y as i64 + dy).clamp(0, h as i64 - 1) as usize;
                        acc += src[sy * w + sx];
                    }
                }
                let want = acc / ((2 * r + 1) * (2 * r + 1)) as f32;
                assert!((fast[y * w + x] - want).abs() < 1e-3, "at {x},{y}");
            }
        }
    }

    #[test]
    fn minmax_matches_naive() {
        let (w, h, r) = (15, 7, 2);
        let src: Vec<f32> = (0..w * h).map(|i| ((i * 53) % 97) as f32).collect();
        for take_max in [false, true] {
            let fast = minmax_plane(&src, w, h, r, take_max);
            for y in 0..h {
                for x in 0..w {
                    let mut best = src[y * w + x];
                    for dy in -(r as i64)..=(r as i64) {
                        for dx in -(r as i64)..=(r as i64) {
                            let sx = (x as i64 + dx).clamp(0, w as i64 - 1) as usize;
                            let sy = (y as i64 + dy).clamp(0, h as i64 - 1) as usize;
                            let v = src[sy * w + sx];
                            best = if take_max { best.max(v) } else { best.min(v) };
                        }
                    }
                    assert_eq!(fast[y * w + x], best, "at {x},{y} max={take_max}");
                }
            }
        }
    }
}

#[cfg(test)]
mod deferred_rows_tests {
    use super::*;

    #[test]
    fn rgb_horizontal_preserves_reference_accumulation_bits() {
        for (w, h) in [(1, 19), (37, 1), (3, 5), (13, 15), (68, 47), (97, 16)] {
            let data = (0..w*h*3).map(|i| {
                let x = (i as u32).wrapping_mul(22_695_477);
                if i % 13 == 0 { -0.0 } else { (x >> 8) as f32 / 16_777_215.0 }
            }).collect();
            let src = ImageF::from_vec(w,h,data);
            for r in [1, 5, 9, 18] {
                let ker: Vec<_> = (0..=r).map(|x| (-((x*x) as f32) / 4.0).exp()).collect();
                let mut out = vec![0.0f32; src.data.len()];
                for (y, d) in out.chunks_mut(w * 3).enumerate() {
                    let s = src.row(y);
                    for x in 0..w {
                        let mut a = [0.0f32; 3];
                        for c in 0..3 {
                            a[c] = ker[0] * s[x * 3 + c];
                        }
                        for k in 1..=r {
                            let wt = ker[k];
                            let xl = (x as i64 - k as i64).max(0) as usize;
                            let xr = (x + k).min(w - 1);
                            for c in 0..3 {
                                a[c] += wt * (s[xl * 3 + c] + s[xr * 3 + c]);
                            }
                        }
                        d[x * 3..x * 3 + 3].copy_from_slice(&a);
                    }
                }
                let actual = conv_rows(&src, &ker);
                assert!(actual.iter().map(|v| v.to_bits()).eq(out.iter().map(|v| v.to_bits())),
                        "{w}x{h} radius={r}");
            }
        }
    }

    #[test]
    fn gaussian_rows_match_eager_float_bits() {
        for (w, h) in [(1, 1), (1, 29), (43, 1), (33, 52), (52, 33), (130, 81)] {
            let data = (0..w*h*3).map(|i| {
                let x = (i as u32).wrapping_mul(22_695_477);
                if i % 13 == 0 { -0.0 } else { (x >> 8) as f32 / 16_777_215.0 }
            }).collect();
            let img = ImageF::from_vec(w, h, data);
            for sigma in [0.0, 3.0, 6.0, 6.01, 12.0, 24.0, 80.0] {
                let expected = gaussian(&img, sigma);
                let rows = gaussian_rows(&img, sigma);
                let mut scratch = Vec::new();
                for y in 0..h {
                    assert!(expected.row(y).iter().map(|x| x.to_bits()).eq(
                        rows.row(y, &mut scratch).iter().map(|x| x.to_bits())
                    ), "{w}x{h} y={y} sigma={sigma}");
                }
            }
        }
    }
}
