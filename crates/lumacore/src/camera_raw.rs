//! Adaptive basic color and tone controls.
use crate::image::{clamp01, ImageF};
use rayon::prelude::*;
const G: usize = 33;

/// Basic panel sliders, all in -100..100.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Basic {
    pub temp: f32,
    pub tint: f32,
    pub exposure: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub saturation: f32,
    pub vibrance: f32,
}

impl Default for Basic {
    fn default() -> Self {
        Self {
            temp: 0.0,
            tint: 0.0,
            exposure: 0.0,
            brightness: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            whites: 0.0,
            blacks: 0.0,
            saturation: 0.0,
            vibrance: 0.0,
        }
    }
}

impl Basic {
    /// Contrast, highlights and shadows are driven by image statistics.
    pub fn needs_stats(&self) -> bool {
        self.contrast != 0.0 || self.highlights != 0.0 || self.shadows != 0.0
    }

    pub fn is_identity(&self) -> bool {
        *self == Basic::default()
    }
}

/// Picture statistics in the 0..255 sRGB scale the table pivots use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub brightest: f32,
    pub luminance: f32,
    pub log_brightest: f32,
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            brightest: 128.0,
            luminance: 128.0,
            log_brightest: 128.0,
        }
    }
}

/// Evaluate white balance, tonal correction and chroma on a compact RGB lattice.
/// Tone controls share a luminance gain to keep saturated colors from drifting.
fn compose(p: &Basic, stats: &Stats) -> Vec<f32> {
    let unit = |v: f32| v.clamp(-100.0, 100.0) * 0.01;
    let (temp, tint) = (unit(p.temp), unit(p.tint));
    let exposure = (unit(p.exposure) * 0.95).exp2();
    let gains = [
        1.0 + 0.22 * temp + 0.10 * tint,
        1.0 - 0.15 * tint,
        1.0 - 0.24 * temp + 0.11 * tint,
    ]
    .map(|v| v * exposure);
    let brightness = unit(p.brightness);
    let gamma = 1.0 + 1.2 * brightness.abs();
    let pivot = (stats.luminance / 255.0).clamp(0.28, 0.70);
    let mid = (0.5 + 0.25 * (pivot - 0.5)).clamp(0.42, 0.58);
    let contrast = unit(p.contrast);
    let shadows = unit(p.shadows);
    let highlights = unit(p.highlights);
    let blacks = unit(p.blacks);
    let whites = unit(p.whites);
    let saturation = 1.0 + unit(p.saturation);
    let vibrance = unit(p.vibrance);
    let mut lut = vec![0.0; G * G * G * 3];
    lut.par_chunks_mut(G * G * 3)
        .enumerate()
        .for_each(|(i, plane)| {
            for (j, out) in plane.chunks_exact_mut(3).enumerate() {
                let rgb = [
                    i as f32 * gains[0] / 32.0,
                    (j / G) as f32 * gains[1] / 32.0,
                    (j % G) as f32 * gains[2] / 32.0,
                ];
                let y = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
                let mut l = clamp01(y);
                if brightness > 0.0 {
                    l = 1.0 - (1.0 - l).powf(gamma);
                }
                if brightness < 0.0 {
                    l = l.powf(gamma);
                }
                let envelope = 4.0 * l * (1.0 - l);
                let lift = (mid - l).max(0.0) / mid;
                let high = (l - mid).max(0.0) / (1.0 - mid);
                let shape = 0.46 * contrast * (l - pivot)
                    + 0.25 * shadows * (0.25 + 0.75 * lift) * (1.0 - high).powi(2)
                    + 0.25 * highlights * (0.25 + 0.75 * high) * (1.0 - lift).powi(2);
                let tone = clamp01(
                    l + envelope * shape + 0.16 * (blacks * (1.0 - l).powi(4) + whites * l.powi(4)),
                );
                let chroma = rgb[0].max(rgb[1]).max(rgb[2]) - rgb[0].min(rgb[1]).min(rgb[2]);
                let sat = saturation * (1.0 + vibrance * (1.0 - clamp01(chroma)).powi(2));
                let scale = sat * ((tone + 0.03) / (y + 0.03)).min(2.0);
                for c in 0..3 {
                    out[c] = clamp01(tone + (rgb[c] - y) * scale);
                }
            }
        });
    lut
}

/// Tetrahedral interpolation visits four vertices rather than eight. The
/// neutral axis only interpolates neutral nodes, even on very dark ramps.
#[inline]
pub fn lookup33(lut: &[f32], c: [f32; 3]) -> [f32; 3] {
    const R: usize = G * G * 3;
    const G_STEP: usize = G * 3;
    const B: usize = 3;
    let [x, y, z] = c.map(|v| clamp01(v) * 32.);
    let [i, j, k] = [x, y, z].map(|v| (v as usize).min(31));
    let o = i * R + j * G_STEP + k * B;
    let (x, y, z) = (x - i as f32, y - j as f32, z - k as f32);
    let (a, b, f, g, h) = if x >= y {
        if y >= z {
            (R, R + G_STEP, x, y, z)
        } else if x >= z {
            (R, R + B, x, z, y)
        } else {
            (B, B + R, z, x, y)
        }
    } else if x >= z {
        (G_STEP, G_STEP + R, y, x, z)
    } else if y >= z {
        (G_STEP, G_STEP + B, y, z, x)
    } else {
        (B, B + G_STEP, z, y, x)
    };
    let channel = |n: usize| {
        let p = o + n;
        lut[p] * (1. - f)
            + lut[p + a] * (f - g)
            + lut[p + b] * (g - h)
            + lut[p + R + G_STEP + B] * h
    };
    [channel(0), channel(1), channel(2)]
}

#[inline(always)]
fn fast_ln_pos(x: f32) -> f32 {
    const SQRT_HALF_BITS: u32 = 0x3f35_04f3;
    let bits = x.to_bits();
    let e = (bits.wrapping_sub(SQRT_HALF_BITS) as i32) >> 23;
    let m = f32::from_bits(bits.wrapping_sub((e as u32) << 23));
    let u = (m - 1.0) / (m + 1.0);
    let u2 = u * u;
    e as f32 * std::f32::consts::LN_2
        + 2.0 * u * (1.0 + u2 * (1.0 / 3.0 + u2 * (1.0 / 5.0 + u2 * (1.0 / 7.0))))
}

/// Picture statistics, sampled every other pixel like the original (parallel & deterministic).
pub fn compute_stats(img: &ImageF) -> Stats {
    compute_stats_mapped(img, |c| c)
}

pub(crate) fn compute_stats_mapped(
    img: &ImageF,
    map: impl Fn([f32; 3]) -> [f32; 3] + Sync,
) -> Stats {
    let rows = (img.h + 1) / 2;
    let cols = (img.w + 1) / 2;
    if rows == 0 || cols == 0 {
        return Stats::default();
    }
    let lut = crate::color::srgb_to_lin_lut();
    let partials: Vec<[f64; 3]> = (0..rows)
        .into_par_iter()
        .map(|ry| {
            let row = img.row(ry * 2);
            let mut b = 0.0f64;
            let mut l = 0.0f64;
            let mut lb = 0.0f64;
            for x in (0..img.w).step_by(2) {
                let c = map([row[x * 3], row[x * 3 + 1], row[x * 3 + 2]]);
                let r = crate::color::srgb_to_lin_with(lut, c[0]);
                let g = crate::color::srgb_to_lin_with(lut, c[1]);
                let bl = crate::color::srgb_to_lin_with(lut, c[2]);
                let m = r.max(g).max(bl);
                b += m as f64;
                l += (0.2126 * r + 0.7152 * g + 0.0722 * bl) as f64;
                let mp = m + 0.0003;
                lb += if mp > 0.0 && mp.is_normal() {
                    fast_ln_pos(mp) as f64
                } else {
                    (mp as f64).ln()
                };
            }
            [b, l, lb]
        })
        .collect();
    let (mut bright, mut lum, mut logb) = (0.0f64, 0.0f64, 0.0f64);
    for p in partials {
        bright += p[0];
        lum += p[1];
        logb += p[2];
    }
    let count = (rows * cols) as f64;
    let enc = |v: f64| crate::color::linear_to_srgb(v as f32) * 255.0;
    Stats {
        brightest: enc(bright / count),
        luminance: enc(lum / count),
        log_brightest: enc((logb / count).exp() - 0.0003),
    }
}

/// Apply a 33^3 table to an image.
pub fn apply_lut33(img: &ImageF, lut: &[f32]) -> ImageF {
    let mut out = img.clone();
    out.par_px_mut().for_each(|p| {
        let c = lookup33(lut, [p[0], p[1], p[2]]);
        p[0] = clamp01(c[0]);
        p[1] = clamp01(c[1]);
        p[2] = clamp01(c[2]);
    });
    out
}

pub(crate) fn prepare(img: &ImageF, p: &Basic, stats: Option<Stats>) -> Option<Vec<f32>> {
    if p.is_identity() {
        return None;
    }
    let stats = stats.unwrap_or_else(|| {
        if p.needs_stats() {
            compute_stats(img)
        } else {
            Stats::default()
        }
    });
    Some(compose(p, &stats))
}

/// Basic adjustments on a working image. Returns None when nothing changes.
pub fn process(img: &ImageF, p: &Basic, stats: Option<Stats>) -> Option<ImageF> {
    prepare(img, p, stats).map(|lut| apply_lut33(img, &lut))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grayscale_stays_monotonic_under_individual_tone_controls() {
        for v in [-100.0, 100.0] {
            for p in [
                Basic {
                    contrast: v,
                    ..Default::default()
                },
                Basic {
                    highlights: v,
                    ..Default::default()
                },
                Basic {
                    shadows: v,
                    ..Default::default()
                },
                Basic {
                    brightness: v,
                    ..Default::default()
                },
                Basic {
                    whites: v,
                    ..Default::default()
                },
                Basic {
                    blacks: v,
                    ..Default::default()
                },
            ] {
                let lut = compose(&p, &Stats::default());
                let mut last = 0.0;
                for n in 0..=255 {
                    let [r, g, b] = lookup33(&lut, [n as f32 / 255.0; 3]);
                    assert!(
                        r + 1e-5 >= last && (r - g).abs() < 1e-5 && (r - b).abs() < 1e-5,
                        "{p:?} / {n}"
                    );
                    last = r;
                }
            }
        }
    }

    #[test]
    fn neutral_settings_compose_to_identity_lut() {
        let lut = compose(&Basic::default(), &Stats::default());
        let mut worst = 0.0f32;
        for (i, v) in lut.iter().enumerate() {
            let axis = match i % 3 {
                0 => i / 3 / 1089,
                1 => (i / 3 / 33) % 33,
                _ => (i / 3) % 33,
            };
            worst = worst.max((v - axis as f32 / 32.0).abs());
        }
        assert!(worst < 1e-5, "identity lut deviates by {worst}");
    }

    #[test]
    fn brightness_is_the_documented_gamma() {
        let b = Basic {
            brightness: 50.0,
            ..Default::default()
        };
        let lut = compose(&b, &Stats::default());
        let g = 1.0 + 0.5 * 1.2;
        let c = lookup33(&lut, [0.5, 0.5, 0.5]);
        let want = 1.0 - (1.0 - 0.5f32).powf(g);
        for v in c {
            assert!((v - want).abs() < 2e-3, "{c:?} vs {want}");
        }
    }

    #[test]
    fn positive_exposure_lifts_mid_grey() {
        let img = ImageF::from_vec(64, 64, vec![0.5; 64 * 64 * 3]);
        let p = Basic {
            exposure: 100.0,
            ..Default::default()
        };
        let out = process(&img, &p, None).unwrap();
        let m = out.luma(crate::color::LUMA709).iter().sum::<f32>() / out.n() as f32;
        assert!(m > 0.6, "mean {m}");
    }

    #[test]
    fn stats_of_flat_grey_are_its_value() {
        let img = ImageF::from_vec(32, 32, vec![0.5; 32 * 32 * 3]);
        let s = compute_stats(&img);
        assert!((s.brightest - 127.5).abs() < 0.01 && (s.luminance - 127.5).abs() < 0.01);
    }
}
