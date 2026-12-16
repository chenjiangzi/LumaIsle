//! 效果 panel: film grain.
//!
//! The original implements grain in its backend C++, which is not readable. Measured on flat grey
//! through `--engine native` (tmp/g19g20): the output is **per-pixel white noise** (lag-1
//! autocorrelation 0, autocorrelation length 0.5 px) with the same amplitude at 12/255, 128/255
//! and 220/255, and the same amplitude on all three channels. 数量 and 大小 are both pure
//! amplitude knobs; 粗糙度 does nothing at all (0/50/100 give byte identical output).
//!
//! It is deterministic: the same image size and settings always give the same grain, so an export
//! can be repeated exactly.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::image::{clamp01, ImageF};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Grain {
    pub amount: f32,
    /// 大小: in the original this is a second amplitude knob, not a spatial scale
    /// (0 → sd 0.036, 100 → sd 0.20 at 数量=100)
    pub size: f32,
    /// 粗糙度: dead in the original (0/50/100 give byte identical output), kept for the API
    pub roughness: f32,
}

impl Default for Grain {
    fn default() -> Self {
        Self { amount: 0.0, size: 25.0, roughness: 50.0 }
    }
}

/// The whole 效果 panel.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Effects {
    pub grain: Grain,
}

impl Default for Effects {
    fn default() -> Self {
        Self { grain: Grain::default() }
    }
}

impl Effects {
    pub fn is_identity(&self) -> bool {
        self.grain.amount <= 0.0
    }

    /// Grain is generated per output pixel, like the original, so `scale` does not change it.
    pub fn apply(&self, img: &ImageF, _scale: f32) -> Option<ImageF> {
        grain(img, &self.grain, _scale)
    }
}

/// Standard deviation of the grain at 数量=100, 大小=0 (measured: 5.57/255).
const GRAIN_BASE: f32 = 0.0364;
/// Extra standard deviation per unit of 大小 (measured: linear, 0.00168 per unit).
const GRAIN_PER_SIZE: f32 = 0.00168;

#[inline]
fn mix(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846ca68b);
    h ^= h >> 16;
    h
}

#[inline]
fn uniform(x: u32, y: u32, seed: u32) -> f32 {
    (mix(x.wrapping_mul(0x9e3779b1) ^ y.wrapping_mul(0x85ebca77) ^ seed) >> 8) as f32 * (1.0 / 16777216.0)
}

/// Uniform in [-1, 1] from the coordinate hash. The original's grain is **uniformly**
/// distributed, not Gaussian: measured mean|d|/sd = 0.862 and kurtosis 1.85 (uniform: 0.866 / 1.8)
/// on both flat grey and photos.
#[inline]
fn signed_uniform(x: u32, y: u32, seed: u32) -> f32 {
    uniform(x, y, seed) * 2.0 - 1.0
}

pub(crate) fn grain_sd(g: &Grain) -> Option<f32> {
    let amount = clamp01(g.amount / 100.0);
    if amount <= 0.0 {
        return None;
    }
    let sd = amount * (GRAIN_BASE + GRAIN_PER_SIZE * g.size.clamp(0.0, 100.0));
    Some(sd * 1.732_050_8)
}

#[inline]
pub(crate) fn grain_delta(x: u32, y: u32, sd: f32) -> f32 {
    signed_uniform(x, y, 0x51ce_b00b) * sd
}

pub fn grain(img: &ImageF, g: &Grain, _scale: f32) -> Option<ImageF> {
    let sd = grain_sd(g)?;
    let mut out = img.clone();
    out.par_rows_mut().enumerate().for_each(|(y, row)| {
        let y32 = y as u32;
        for (x, o) in row.chunks_exact_mut(3).enumerate() {
            let n = grain_delta(x as u32, y32, sd);
            o[0] = clamp01(o[0] + n);
            o[1] = clamp01(o[1] + n);
            o[2] = clamp01(o[2] + n);
        }
    });
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: usize, h: usize, v: f32) -> ImageF {
        let mut img = ImageF::new(w, h);
        for i in 0..w * h {
            img.set(i, [v; 3]);
        }
        img
    }

    fn std_of(img: &ImageF) -> f32 {
        let m = img.data.iter().sum::<f32>() / img.data.len() as f32;
        (img.data.iter().map(|a| (a - m) * (a - m)).sum::<f32>() / img.data.len() as f32).sqrt()
    }

    #[test]
    fn default_grain_is_identity() {
        assert!(Effects::default().is_identity());
        assert!(grain(&flat(16, 16, 0.5), &Grain::default(), 1.0).is_none());
    }

    #[test]
    fn grain_is_zero_mean_with_the_promised_strength_at_mid_grey() {
        let out = grain(&flat(128, 128, 0.5), &Grain { amount: 100.0, ..Default::default() }, 1.0).unwrap();
        let m = out.data.iter().sum::<f32>() / out.data.len() as f32;
        assert!((m - 0.5).abs() < 0.005, "mean {m}");
        let s = std_of(&out);
        assert!((s - 0.08).abs() < 0.02, "std {s}");
    }

    #[test]
    fn grain_is_white_noise_at_the_measured_amplitude() {
        // 原版颗粒在平灰图上就是 1 px 白噪声：滞后 1 的自相关为 0（实测 -0.00），
        // 幅度只由 数量 与 大小 决定，且与亮度无关（12/128/220 三档逐像素同方差）。
        let g = Grain { amount: 60.0, size: 40.0, roughness: 30.0 };
        let flat32 = grain(&flat(128, 128, 32.0 / 255.0), &g, 1.0).unwrap();
        let flat128 = grain(&flat(128, 128, 0.5), &g, 1.0).unwrap();
        let flat220 = grain(&flat(128, 128, 220.0 / 255.0), &g, 1.0).unwrap();
        let (a, b, c) = (std_of(&flat32), std_of(&flat128), std_of(&flat220));
        assert!((b - 0.0617).abs() < 0.008, "sd at 60/40 {b}");
        // 原版没有亮度加权：220/255 顶到 1.0 才会被钳位削掉尾巴（这里留了 3.5σ 的余量）
        assert!((a / b - 1.0).abs() < 0.03 && (c / b - 1.0).abs() < 0.03, "{a} {b} {c}");
        assert!(flat32.data.iter().chain(&flat128.data).chain(&flat220.data).all(|v| (0.0..=1.0).contains(v)));
        // 粗糙度 is a dead slider in the original: it must not change anything.
        let rough = grain(&flat(128, 128, 0.5), &Grain { roughness: 100.0, ..g }, 1.0).unwrap();
        assert_eq!(flat128.data, rough.data);
        let m = flat128.data.iter().sum::<f32>() / flat128.data.len() as f32;
        let d: Vec<f32> = flat128.data.chunks_exact(3).map(|p| p[0] - m).collect();
        let lag1: f32 = (0..128).map(|y| (0..127).map(|x| d[y * 128 + x] * d[y * 128 + x + 1]).sum::<f32>() / 127.0).sum::<f32>() / 128.0;
        let corr = lag1 / (d.iter().map(|v| v * v).sum::<f32>() / d.len() as f32);
        assert!(corr.abs() < 0.05, "lag 1 autocorrelation {corr}");
    }

    #[test]
    fn grain_is_deterministic() {
        let img = flat(64, 64, 0.4);
        let g = Grain { amount: 60.0, size: 10.0, roughness: 20.0 };
        assert_eq!(grain(&img, &g, 1.0).unwrap().data, grain(&img, &g, 1.0).unwrap().data);
    }
}
