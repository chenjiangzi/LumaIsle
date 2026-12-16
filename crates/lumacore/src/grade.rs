//! Colour grading wheels (group 18).
use crate::image::{clamp01, ImageF};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Wheel {
    /// hue in degrees, saturation and luminance in 0..100
    pub h: f32,
    pub s: f32,
    pub l: f32,
}

impl Default for Wheel {
    fn default() -> Self {
        Self { h: 0.0, s: 0.0, l: 50.0 }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Grade {
    pub shadows: Wheel,
    pub midtones: Wheel,
    pub highlights: Wheel,
    pub global: Wheel,
    pub blending: f32,
    pub balance: f32,
}

impl Default for Grade {
    fn default() -> Self {
        Self { shadows: Wheel::default(), midtones: Wheel::default(), highlights: Wheel::default(), global: Wheel::default(), blending: 50.0, balance: 0.0 }
    }
}

impl Grade {
    pub fn is_identity(&self) -> bool {
        *self == Grade::default()
    }
}

/// Hue helper of the original wheel conversion, same branch structure and f64 arithmetic
/// so that values on a rounding boundary round the same way.
fn hue2(p: f64, q: f64, t: f64) -> f64 {
    let t = t.rem_euclid(1.0);
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    }
    if t < 0.5 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
    }
    p
}

/// The wheel colour as whole-number RGB on the 0..255 scale: HSL with hue in degrees,
/// saturation 0..1 and lightness fixed at 0.5, rounded like the original.
pub fn wheel_rgb(h_deg: f32, s: f32) -> [f32; 3] {
    let l = 0.5f64;
    let s = s as f64;
    if s == 0.0 {
        return [(l * 255.0).round() as f32; 3];
    }
    let h = h_deg as f64 / 360.0;
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    [hue2(p, q, h + 1.0 / 3.0), hue2(p, q, h), hue2(p, q, h - 1.0 / 3.0)].map(|v| (v * 255.0).round() as f32)
}

fn wheel_offset(w: &Wheel) -> [f32; 4] {
    let s = (w.s / 100.0).clamp(0.0, 1.0);
    let rgb = wheel_rgb(w.h, s);
    [
        (rgb[0] - 128.0) / 255.0 * s,
        (rgb[1] - 128.0) / 255.0 * s,
        (rgb[2] - 128.0) / 255.0 * s,
        ((w.l - 50.0) / 50.0).clamp(-1.0, 1.0),
    ]
}

/// Per-luminance weights for shadows, midtones and highlights (256 entries each).
pub fn weights(blending: f32, balance: f32) -> [Vec<f32>; 3] {
    let t = ((balance + 100.0) / 200.0).clamp(0.0, 1.0);
    let blend=blending.clamp(0.,100.);
    // Previously both endpoints clipped for the lower half of the slider.
    // Crossfade into a gentler slope below midpoint. The neutral point stays
    // unchanged and both ends still reach a pure shadow / highlight.
    let half = 0.1 + (100.0 - blend.max(50.)) * 0.9 / 100.0;
    let softness=(1.-blend/50.).max(0.);
    let mut out = [vec![0.0f32; 256], vec![0.0f32; 256], vec![0.0f32; 256]];
    for i in 0..256 {
        let y = i as f32 / 255.0;
        let lo = (t - half).max(0.0);
        let mut hi = (t + half).min(1.0);
        if hi <= lo {
            hi = lo + 0.000001;
        }
        let smooth=crate::color::smoothstep(lo,hi,y);
        let linear=((y-lo)/(hi-lo)).clamp(0.,1.);
        let s=smooth+(linear-smooth)*softness;
        out[0][i] = 1.0 - s;
        out[1][i] = 4.0 * s * (1.0 - s);
        out[2][i] = s;
    }
    out
}

pub(crate) struct PreparedGrade {
    delta: [[f32; 3]; 256],
}

impl PreparedGrade {
    pub(crate) fn new(g: &Grade) -> Option<Self> {
        if g.is_identity() {
            return None;
        }
        let w = weights(g.blending, g.balance);
        let off = [wheel_offset(&g.shadows), wheel_offset(&g.midtones), wheel_offset(&g.highlights), wheel_offset(&g.global)];
        let mut delta = [[0.0f32; 3]; 256];
        for i in 0..256 {
            let (ws, wm, wh) = (w[0][i], w[1][i], w[2][i]);
            let add = (off[0][3] * ws + off[1][3] * wm + off[2][3] * wh + off[3][3]) * 0.15;
            for c in 0..3 {
                delta[i][c] = off[0][c] * ws + off[1][c] * wm + off[2][c] * wh + off[3][c] + add;
            }
        }
        Some(Self { delta })
    }

    #[inline]
    pub(crate) fn apply_pixel(&self, p: [f32; 3]) -> [f32; 3] {
        let idx = ((0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2]) * 255.0).clamp(0.0, 255.0) as usize;
        let d = self.delta[idx];
        [clamp01(p[0] + d[0]), clamp01(p[1] + d[1]), clamp01(p[2] + d[2])]
    }
}

pub fn apply(img: &ImageF, g: &Grade) -> Option<ImageF> {
    let pg = PreparedGrade::new(g)?;
    let mut out = img.clone();
    out.par_px_mut().for_each(|p| p.copy_from_slice(&pg.apply_pixel([p[0], p[1], p[2]])));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_follow_the_original_shape() {
        let w = weights(50.0, 0.0);
        // shadows and highlights are complementary; midtones are added on top (peaks at mid grey)
        for i in 0..256 {
            assert!((w[0][i] + w[2][i] - 1.0).abs() < 1e-5, "row {i}");
        }
        assert!((w[0][0] - 1.0).abs() < 1e-6 && (w[2][255] - 1.0).abs() < 1e-6);
        assert!((w[1][128] - 1.0).abs() < 1e-3 && w[1][0].abs() < 1e-6 && w[1][255].abs() < 1e-6);
    }

    #[test]
    fn blend_changes_the_transition_below_and_above_the_default(){
        let w:Vec<_>=[0.,25.,50.,75.,100.].into_iter().map(|b|weights(b,0.)[2][92]).collect();
        for pair in w.windows(2){assert!(pair[0]>pair[1],"{w:?}");}
    }

    #[test]
    fn luminance_offset_lifts_all() {
        let g = Grade { global: Wheel { l: 100.0, ..Default::default() }, ..Default::default() };
        let img = ImageF::from_vec(4, 4, vec![0.4; 48]);
        let out = apply(&img, &g).unwrap();
        assert!(out.get(0)[0] > 0.5);
    }
}
