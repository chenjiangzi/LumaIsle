//! Calibration (group 21): primary hue and saturation in HSV.
use crate::color::{hsv_to_rgb, rgb_to_hsv, smoothstep};
use crate::image::{clamp01, ImageF};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct Calibration {
    pub red_hue: f32,
    pub green_hue: f32,
    pub blue_hue: f32,
    pub red_sat: f32,
    pub green_sat: f32,
    pub blue_sat: f32,
}

impl Calibration {
    pub fn is_identity(&self) -> bool {
        *self == Calibration::default()
    }
}

fn hue_angle_dist(h: f32, center: f32) -> f32 {
    let mut d = h - center;
    if d > 180.0 {
        d -= 360.0;
    } else if d < -180.0 {
        d += 360.0;
    }
    d.abs()
}

fn weights(h: f32, s: f32) -> [f32; 3] {
    if s < 0.05 {
        return [0.0; 3];
    }
    [1.0 - smoothstep(15.0, 45.0, hue_angle_dist(h, 0.0)), 1.0 - smoothstep(15.0, 45.0, hue_angle_dist(h, 120.0)), 1.0 - smoothstep(15.0, 45.0, hue_angle_dist(h, 240.0))]
}

pub(crate) struct PreparedCalibration {
    hue: [f32; 3],
    sat: [f32; 3],
}

impl PreparedCalibration {
    pub(crate) fn new(c: &Calibration) -> Option<Self> {
        if c.is_identity() {
            return None;
        }
        Some(Self {
            hue: [c.red_hue * 1.8, c.green_hue * 1.8, c.blue_hue * 1.8],
            sat: [1.0 + c.red_sat / 100.0, 1.0 + c.green_sat / 100.0, 1.0 + c.blue_sat / 100.0],
        })
    }

    #[inline]
    pub(crate) fn apply_pixel(&self, p: [f32; 3]) -> [f32; 3] {
        let hsv = rgb_to_hsv(p);
        let w = weights(hsv[0], hsv[1]);
        let total = w[0] + w[1] + w[2];
        if total <= 0.01 {
            return p.map(clamp01);
        }
        let inv = 1.0 / total;
        let ho = (w[0] * self.hue[0] + w[1] * self.hue[1] + w[2] * self.hue[2]) * inv;
        let ss = (w[0] * self.sat[0] + w[1] * self.sat[1] + w[2] * self.sat[2]) * inv;
        let mut nh = hsv[0] + ho;
        if nh < 0.0 {
            nh += 360.0;
        } else if nh >= 360.0 {
            nh -= 360.0;
        }
        let ns = (hsv[1] * ss).clamp(0.0, 1.0);
        hsv_to_rgb([nh, ns, hsv[2]]).map(clamp01)
    }
}

pub fn apply(img: &ImageF, c: &Calibration) -> Option<ImageF> {
    let pc = PreparedCalibration::new(c)?;
    let mut out = img.clone();
    out.par_px_mut().for_each(|p| p.copy_from_slice(&pc.apply_pixel([p[0], p[1], p[2]])));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grey_is_untouched() {
        let c = Calibration { red_hue: 50.0, blue_sat: 80.0, ..Default::default() };
        let img = ImageF::from_vec(2, 2, vec![0.5; 12]);
        let out = apply(&img, &c).unwrap();
        assert_eq!(out.data, img.data);
    }

    #[test]
    fn red_saturation_drops_pure_red() {
        let c = Calibration { red_sat: -100.0, ..Default::default() };
        let img = ImageF::from_vec(1, 1, vec![0.8, 0.1, 0.1]);
        let out = apply(&img, &c).unwrap();
        let v = out.get(0);
        assert!((v[0] - v[1]).abs() < 1e-4);
    }
}
