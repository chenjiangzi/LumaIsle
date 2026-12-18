//! Fine, directional luminance repair. Estimates are restricted to the face
//! oval, above the highest brow or inside the skin mask. No resynthesis of a
//! face and no transfer of colours from a neighbouring person.
use crate::{
    color::smoothstep,
    image::{clamp01, ImageF},
    liquify::sample,
    makeup,
    skin::{luma, skin_weight},
};

/// A coordinate frame attached to the outer eye corners. Lengths are in pixels.
#[derive(Clone, Copy)]
pub(crate) struct Frame {
    pub origin: [f32; 2],
    pub axis: [f32; 2],
    pub span: f32,
}
impl Frame {
    pub fn new(image: &ImageF, lm: &[[f32; 2]]) -> Option<Self> {
        if lm.len() < 468 {
            return None;
        }
        let p = |i: usize| [lm[i][0] * image.w as f32, lm[i][1] * image.h as f32];
        let [x, y] = p(33);
        let [u, v] = p(263);
        let span = (u - x).hypot(v - y);
        if !span.is_finite() || span < 14.0 {
            return None;
        }
        let axis = [(u - x) / span, (v - y) / span];
        Some(Self {
            origin: [(x + u) * 0.5, (y + v) * 0.5],
            axis,
            span,
        })
    }

    pub fn xy(&self, x: f32, y: f32) -> [f32; 2] {
        let [u, v] = self.axis;
        [
            self.origin[0] + (u * x - v * y) * self.span,
            self.origin[1] + (v * x + u * y) * self.span,
        ]
    }

    pub fn uv(&self, x: f32, y: f32) -> [f32; 2] {
        let [u, v] = self.axis;
        let dx = (x - self.origin[0]) / self.span;
        let dy = (y - self.origin[1]) / self.span;
        [dx * u + dy * v, dy * u - dx * v]
    }
}

/// Identify shallow, elongated valleys by comparing both sides normal to
/// the brow. Require support along the tangent. Re-use one small face crop
/// rather than allocating full-frame masks for each scale.
pub(crate) fn soften_forehead(img: &mut ImageF, lm: &[[f32; 2]], amount: f32) -> usize {
    let Some(frame) = Frame::new(img, lm) else {
        return 0;
    };
    if frame.span < 27. || amount <= 0. {
        return 0;
    }
    let (w, h) = (img.w, img.h);
    let local = |i: usize| frame.uv(lm[i][0] * w as f32, lm[i][1] * h as f32);
    let upper = local(10)[1] + 0.024;
    let lower = [70, 63, 105, 66, 107, 336, 296, 334, 293, 300]
        .into_iter()
        .map(|i| local(i)[1])
        .fold(f32::INFINITY, f32::min)
        - 0.030;
    if lower - upper < 0.065 || upper < -1.7 || lower > 0.07 {
        return 0;
    }
    let corners = [
        frame.xy(-0.58, upper),
        frame.xy(0.58, upper),
        frame.xy(-0.58, lower),
        frame.xy(0.58, lower),
    ];
    let radius = (frame.span * 0.014).clamp(1.4, 12.);
    let pad = (radius * 4.).ceil() + 3.;
    let bounds = |axis: usize, n: usize| {
        let lo = corners
            .iter()
            .map(|p| p[axis])
            .fold(f32::INFINITY, f32::min);
        let hi = corners
            .iter()
            .map(|p| p[axis])
            .fold(f32::NEG_INFINITY, f32::max);
        (
            ((lo - pad).max(0.) as usize).min(n),
            ((hi + pad).ceil().max(0.) as usize).min(n),
        )
    };
    let (x0, x1) = bounds(0, w);
    let (y0, y1) = bounds(1, h);
    if x0 >= x1 || y0 >= y1 {
        return 0;
    }
    let region = img.crop(x0, y0, x1 - x0, y1 - y0);
    let oval: Vec<_> = makeup::FACE_OVAL
        .iter()
        .map(|&n| {
            [
                lm[n][0] * w as f32 - x0 as f32,
                lm[n][1] * h as f32 - y0 as f32,
            ]
        })
        .collect();
    let mask = makeup::polygon_mask(region.w, region.h, &oval, (frame.span * 0.009).max(0.7));
    let [u, v] = frame.axis;
    // A fringe can cross the landmark oval. Reject likely hair and large
    // luminance changes relative to the subject's own brow-to-cheek region.
    let zone = if crate::local::segmentation_model().is_some() {
        crate::local::hair_zone(img).ok()
    } else {
        None
    };
    let mut baseline = Vec::new();
    for side in [-1., 1.] {
        for row in 0..7 {
            let [x, y] = frame.xy(side * 0.30, 0.14 + row as f32 * 0.031);
            let c = sample(img, x, y);
            if skin_weight(c) > 0.25 {
                baseline.push(luma(c));
            }
        }
    }
    baseline.sort_by(f32::total_cmp);
    let reference = baseline.get(baseline.len() / 2).copied().unwrap_or(0.);
    let mut changed = 0;
    for j in 0..region.h {
        for i in 0..region.w {
            let idx = j * region.w + i;
            if mask[idx] < 0.8 {
                continue;
            }
            let [a, b] = frame.uv((x0 + i) as f32 + 0.5, (y0 + j) as f32 + 0.5);
            if b <= upper || b >= lower || a.abs() >= 0.56 {
                continue;
            }
            let src = region.get(idx);
            let lum = luma(src);
            let skin = skin_weight(src);
            if lum < reference * 0.61
                || zone
                    .as_ref()
                    .is_some_and(|f| f((x0 + i) as f32 + 0.5, (y0 + j) as f32 + 0.5) > 0.21)
            {
                continue;
            }
            if skin < 0.085 || lum < 0.14 || lum > 0.93 {
                continue;
            }
            let taper = smoothstep(0., 0.065, (b - upper).min(lower - b))
                * (1. - smoothstep(0.34, 0.56, a.abs()));
            if taper <= 0. {
                continue;
            }
            let at = |tx: f32, ty: f32| {
                sample(
                    &region,
                    i as f32 + tx * u - ty * v,
                    j as f32 + tx * v + ty * u,
                )
            };
            let mut best = 0.0f32;
            for r in [radius, radius * 1.9] {
                let top = at(0., -r);
                let bottom = at(0., r);
                let (lt, lb) = (luma(top), luma(bottom));
                let depth = (lt + lb) * 0.5 - lum;
                if depth < 0.004 || depth > 0.195 || lt.min(lb) - lum < 0.0015 {
                    continue;
                }
                let chroma = (0..3)
                    .map(|k| {
                        ((top[k] - lt) - (bottom[k] - lb))
                            .abs()
                            .max(((src[k] - lum) - (top[k] + bottom[k] - lt - lb) * 0.5).abs())
                    })
                    .fold(0f32, f32::max);
                if chroma > 0.084 || (lt - lb).abs() > 0.104 {
                    continue;
                }
                // A crease persists over several samples, while a spot, a
                // broken hairline and a pore have poor directional support.
                let mut support = 0.;
                for t in [-2., -1., 1., 2.] {
                    let along = t * r;
                    let valley =
                        0.5 * (luma(at(along, -r)) + luma(at(along, r))) - luma(at(along, 0.));
                    support += smoothstep(0.002, 0.012, valley);
                }
                let coherence = smoothstep(1.1, 3.6, support);
                let weight = coherence
                    * smoothstep(0.004, 0.023, depth)
                    * (1. - smoothstep(0.085, 0.195, depth))
                    * (1. - smoothstep(0.03, 0.084, chroma))
                    * (1. - smoothstep(0.035, 0.104, (lt - lb).abs()));
                best = best.max(weight * depth.min(0.079));
            }
            let gain = best * taper * skin.sqrt() * amount.clamp(0., 1.) * 0.82;
            if gain > 0.0003 {
                img.set((y0 + j) * w + x0 + i, src.map(|v| clamp01(v + gain)));
                changed += 1;
            }
        }
    }
    changed
}

/// Save a narrow, feathered band around the eyes while the skin tools run.
/// Eye-specific details are applied to the restored pixels afterwards.
pub(crate) struct EyeGuard(Vec<(usize, [f32; 3], f32)>);
impl EyeGuard {
    pub(crate) fn capture(im: &ImageF, lm: &[[f32; 2]]) -> Self {
        let mut saved = Vec::new();
        let Some(f) = Frame::new(im, lm) else {
            return Self(saved);
        };
        for ids in [[33, 133, 159, 145], [263, 362, 386, 374]] {
            let center = |axis: usize| ids.iter().map(|&n| lm[n][axis]).sum::<f32>() * 0.25;
            let (cx, cy) = (center(0) * im.w as f32, center(1) * im.h as f32);
            // The eyelid has nearly constant height through most of its
            // length. Protect its corners too, even on small tilted faces.
            let local = |i: usize| f.uv(lm[i][0] * im.w as f32, lm[i][1] * im.h as f32);
            let half_width = (local(ids[0])[0] - local(ids[1])[0]).abs() * 0.5;
            let plateau = (half_width * 0.83).clamp(0.065, 0.16);
            let height =
                ((local(ids[2])[1] - local(ids[3])[1]).abs() * 0.5 + 0.062).clamp(0.11, 0.148);
            let r = f.span * 0.36;
            for y in ((cy - r) as usize)..((cy + r).ceil() as usize).min(im.h) {
                for x in ((cx - r) as usize)..((cx + r).ceil() as usize).min(im.w) {
                    let [u, v] = f.uv(
                        x as f32 + 0.5 - cx + f.origin[0],
                        y as f32 + 0.5 - cy + f.origin[1],
                    );
                    let d = ((u.abs() - plateau).max(0.) / 0.093).powi(2) + (v / height).powi(2);
                    let t = 1. - smoothstep(1., 2.16, d);
                    if t > 0. {
                        let idx = y * im.w + x;
                        saved.push((idx, im.get(idx), t));
                    }
                }
            }
        }
        Self(saved)
    }
    pub(crate) fn restore(self, im: &mut ImageF) {
        for (i, orig, k) in self.0 {
            let new = im.get(i);
            im.set(
                i,
                if k >= 1. {
                    orig
                } else {
                    std::array::from_fn(|c| new[c] + k * (orig[c] - new[c]))
                },
            );
        }
    }
}

/// Texture-preserving skin repair at the scale of the face. Correct small
/// mid-frequency variations, leaving the fine residual and strong edges intact.
pub(crate) fn preserve_pores(img: &mut ImageF, lm: &[[f32; 2]], mask: &[f32], amount: f32) {
    let Some(f) = Frame::new(img, lm) else { return };
    if amount <= 0. || mask.len() != img.n() || f.span < 24. {
        return;
    }
    let (w, h) = (img.w, img.h);
    let y = img.luma([0.2126, 0.7152, 0.0722]);
    let r = (f.span * 0.005).clamp(0.95, 3.);
    let fine = crate::skin::blur_plane_mono(&y, w, h, r);
    let broad = crate::skin::blur_plane_mono(&y, w, h, (r * 3.8).min(10.));
    let mut protect = vec![false; w * h];
    for set in [
        makeup::BROW_LEFT,
        makeup::BROW_RIGHT,
        makeup::EYE_LEFT,
        makeup::EYE_RIGHT,
        makeup::LIPS_OUTER,
    ] {
        let pts: Vec<_> = set
            .iter()
            .map(|&n| [lm[n][0] * w as f32, lm[n][1] * h as f32])
            .collect();
        let keep = makeup::polygon_mask(w, h, &pts, (r * 1.4).max(1.));
        for (p, k) in protect.iter_mut().zip(keep) {
            *p |= k > 0.035;
        }
    }
    for (i, &m) in mask.iter().enumerate() {
        if m < 0.7 || protect[i] {
            continue;
        }
        let [u, v] = f.uv((i % w) as f32, (i / w) as f32);
        if u.abs() > 0.57 || v > 0.91 || v < -0.53 || (u.abs() < 0.19 && v > 0.21 && v < 0.45) {
            continue;
        }
        let delta = broad[i] - fine[i];
        let old = img.get(i);
        let gain = (1. - smoothstep(0.027, 0.088, delta.abs()))
            * (1. - smoothstep(0.032, 0.105, (y[i] - fine[i]).abs()))
            * m
            * skin_weight(old).sqrt()
            * amount.clamp(0., 1.)
            * 0.80;
        if gain > 0.001 {
            img.set(i, old.map(|c| clamp01(c + gain * delta)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (ImageF, Vec<[f32; 2]>) {
        let mut lm = vec![[0.5, 0.52]; 478];
        lm[33] = [0.27, 0.52];
        lm[263] = [0.73, 0.52];
        for (k, &n) in makeup::FACE_OVAL.iter().enumerate() {
            let theta = std::f32::consts::TAU * k as f32 / makeup::FACE_OVAL.len() as f32;
            lm[n] = [0.5 + 0.39 * theta.sin(), 0.53 - 0.43 * theta.cos()];
        }
        for n in [70, 63, 105, 66, 107, 336, 296, 334, 293, 300] {
            lm[n][1] = 0.42;
        }
        (
            ImageF::from_vec(256, 256, [0.76, 0.53, 0.40].repeat(256 * 256)),
            lm,
        )
    }
    #[test]
    fn eye_guard_restores_only_local_pixels() {
        let (mut im, mut lm) = fixture();
        for i in [33, 133, 159, 145] {
            lm[i] = [0.33, 0.45];
        }
        for i in [263, 362, 386, 374] {
            lm[i] = [0.67, 0.45];
        }
        let eyes = EyeGuard::capture(&im, &lm);
        let original = im.get(0);
        im.data.fill(0.3);
        eyes.restore(&mut im);
        assert_eq!(im.get(115 * 256 + 84), original);
        assert_eq!(im.get(115 * 256 + 171), original);
        assert_eq!(im.get(149 * 256 + 170), [0.3; 3]);
    }
    #[test]
    fn forehead_leaves_skin_brows_and_isolated_marks_unchanged() {
        let (mut im, lm) = fixture();
        for x in 68..185 {
            im.set(73 * 256 + x, [0.68, 0.45, 0.32]);
            im.set(105 * 256 + x, [0.28, 0.18, 0.15]);
        }
        im.set(48 * 256 + 120, [0.67, 0.44, 0.31]);
        let original = im.clone();
        assert!(soften_forehead(&mut im, &lm, 1.) > 85);
        assert!(im.get(73 * 256 + 118)[0] > 0.72);
        for n in 0..im.n() {
            if n / 256 != 73 {
                assert_eq!(im.get(n), original.get(n));
            }
        }
    }
    #[test]
    fn recover_midtones_without_erasing_microtexture() {
        let (mut im, lm) = fixture();
        for i in 0..im.n() {
            let y = (i / 256) as f32;
            let wave = 0.026 * (y * 0.66).sin() + if i % 2 == 0 { 0.012 } else { -0.012 };
            im.set(i, im.get(i).map(|x| x + wave));
        }
        let at = |img: &ImageF, x: usize, y: usize| img.get(y * 256 + x)[1];
        let before = at(&im, 90, 135) - at(&im, 91, 135);
        let rough = |img: &ImageF| {
            (139..156)
                .map(|y| (at(img, 90, y) - at(img, 90, y + 1)).abs())
                .sum::<f32>()
        };
        let old = rough(&im);
        preserve_pores(&mut im, &lm, &vec![1.; 256 * 256], 0.8);
        assert!((before - (at(&im, 90, 135) - at(&im, 91, 135))).abs() < 0.003);
        assert!(rough(&im) < old * 0.85);
    }
}
