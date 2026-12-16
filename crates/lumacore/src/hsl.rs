//! HSL colour mixer (group 17): per-colour hue / saturation / luminance tables.
use crate::color::{hls_to_rgb, rgb_to_hls};
use crate::curves::natural_spline_table;
use crate::image::ImageF;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

const KNOTS: [f32; 10] = [0.0, 15.0, 30.0, 45.0, 75.0, 90.0, 120.0, 145.0, 165.0, 180.0];

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct ColorVals {
    pub red: f32,
    pub orange: f32,
    pub yellow: f32,
    pub green: f32,
    pub light_green: f32,
    pub blue: f32,
    pub purple: f32,
    pub magenta: f32,
}

impl ColorVals {
    pub fn is_zero(&self) -> bool {
        *self == ColorVals::default()
    }

    fn scaled(&self, k: f32) -> [f32; 10] {
        let f = |v: f32| (v / 100.0 * k).round();
        [
            f(self.red),
            f(self.red),
            f(self.orange),
            f(self.yellow),
            f(self.green),
            f(self.light_green),
            f(self.blue),
            f(self.purple),
            f(self.magenta),
            f(self.red),
        ]
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct Hsl {
    pub hue: ColorVals,
    pub sat: ColorVals,
    pub lum: ColorVals,
}

impl Hsl {
    pub fn is_identity(&self) -> bool {
        *self == Hsl::default()
    }

    /// Three 181-entry tables (hue, saturation, luminance), values rounded like the original.
    pub fn luts(&self) -> [Vec<f32>; 3] {
        let build = |v: &ColorVals, k: f32| -> Vec<f32> {
            if v.is_zero() {
                return vec![0.0f32; 181];
            }
            let ys = v.scaled(k);
            let mut t = natural_spline_table(&KNOTS, &ys, 181);
            for x in &mut t {
                *x = x.round();
            }
            t
        };
        [build(&self.hue, 40.0), build(&self.sat, 100.0), build(&self.lum, 25.0)]
    }
}

#[inline]
pub(crate) fn apply_pixel(c: [f32; 3], hue: &[f32], sat: &[f32], lum: &[f32]) -> [f32; 3] {
    let hls = rgb_to_hls(c);
    let idx = (hls[0] * 0.5).clamp(0.0, 180.0) as usize;
    let mut nh = hls[0] + hue[idx] * 0.5;
    if nh < 0.0 {
        nh += 360.0;
    } else if nh >= 360.0 {
        nh -= 360.0;
    }
    let ns = (hls[2] + sat[idx] / 255.0).clamp(0.0, 1.0);
    let nl = (hls[1] + lum[idx] * 0.25 / 255.0).clamp(0.0, 1.0);
    hls_to_rgb([nh, nl, ns]).map(crate::image::clamp01)
}

pub fn apply(img: &ImageF, h: &Hsl) -> Option<ImageF> {
    if h.is_identity() {
        return None;
    }
    let [hue, sat, lum] = h.luts();
    let mut out = img.clone();
    out.par_px_mut().for_each(|p| {
        let rgb = apply_pixel([p[0], p[1], p[2]], &hue, &sat, &lum);
        p.copy_from_slice(&rgb);
    });
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_tables_are_zero() {
        let [h, s, l] = Hsl::default().luts();
        assert!(h.iter().all(|&v| v == 0.0) && s.iter().all(|&v| v == 0.0) && l.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn red_saturation_hit_only_reds() {
        let h = Hsl { sat: ColorVals { red: -100.0, ..Default::default() }, ..Default::default() };
        let [_, s, _] = h.luts();
        assert_eq!(s[0], -100.0);
        // the original spline rings after a steep change; exact values are covered by tests/golden_js.rs
        // pure red, pure green and grey patches
        let mut img = ImageF::new(3, 1);
        img.set(0, [0.8, 0.2, 0.2]);
        img.set(1, [0.2, 0.8, 0.2]);
        img.set(2, [0.5, 0.5, 0.5]);
        let out = apply(&img, &h).unwrap();
        let r = out.get(0);
        // HLS saturation of the patch is 0.6; the table removes 100/255, leaving about 0.21
        assert!((r[0] - r[1]).abs() < 0.25, "red desaturated: {r:?}");
        let g = out.get(1);
        assert!((g[1] - g[0]).abs() > 0.5, "green untouched: {g:?}");
    }
}
