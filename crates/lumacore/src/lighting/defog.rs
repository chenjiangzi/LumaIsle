//! Single-image dehazing. Dark channel prior and luminance-guided filtering
//! (He, Sun & Tang, CVPR 2009, ECCV 2010). Work on a bounded proxy; apply
//! the inverse scattering model to the actual pixels, not an upsampled image.
use super::Map;
use crate::color::smoothstep;
use crate::image::{box_mean, clamp01, minmax_plane, ImageF};
use rayon::prelude::*;

#[derive(Debug, Clone, Copy)]
pub struct Meter {
    pub haze: f32,
    pub air: [f32; 3],
    pub flat: f32,
}
fn luma(p: [f32; 3]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}
fn dark(p: [f32; 3]) -> f32 {
    p[0].min(p[1]).min(p[2])
}
fn bright(p: [f32; 3]) -> f32 {
    p[0].max(p[1]).max(p[2])
}
fn percentile(hist: &[usize; 256], t: f32, n: usize) -> f32 {
    let mut seen = 0;
    for (i, &num) in hist.iter().enumerate() {
        seen += num;
        if seen >= (t * n as f32).ceil() as usize {
            return i as f32 / 255.;
        }
    }
    1.
}
fn hist(v: f32) -> usize {
    (clamp01(v) * 255.).round() as usize
}

fn atmosphere(img: &ImageF, low: &[f32]) -> Meter {
    let n = img.n().max(1);
    let mut floor = [0usize; 256];
    let mut lum = [0usize; 256];
    for (i, &v) in low.iter().enumerate() {
        floor[hist(v)] += 1;
        lum[hist(luma(img.get(i)))] += 1;
    }
    let v = |t| percentile(&floor, t, n);
    let y = |t| percentile(&lum, t, n);
    let cut = v(0.988);
    let mut air = [0.; 3];
    let mut weights = 0.;
    // A robust average avoids choosing one lamp or specular highlight.
    for (i, _) in low.iter().enumerate().filter(|(_, d)| **d >= cut - 0.002) {
        let c = img.get(i);
        let w = (0.25 + 0.75 * luma(c)) * (1. - 0.85 * smoothstep(0.17, 0.48, bright(c) - dark(c)));
        for k in 0..3 {
            air[k] += w * c[k];
        }
        weights += w;
    }
    let mean = air.map(|x| clamp01(x / weights.max(1e-6)));
    let white = luma(mean).clamp(0.39, 0.99);
    let air =
        mean.map(|v| (white + 1.12 * (v - luma(mean)).clamp(-0.125, 0.125)).clamp(0.3, 0.997));
    let span = y(0.93) - y(0.07);
    let veil = v(0.36) / white;
    let flat = 1. - smoothstep(0.26, 0.72, span);
    let haze =
        (0.74 * smoothstep(0.055, 0.48, veil) + 0.26 * flat) * smoothstep(0.18, 0.49, y(0.93));
    Meter { haze, air, flat }
}

fn minimum(work: &ImageF) -> Vec<f32> {
    let radius = ((work.w.min(work.h) as f32 * 0.009).round() as usize).clamp(1, 16);
    let values = (0..work.n()).map(|i| dark(work.get(i))).collect::<Vec<_>>();
    minmax_plane(&values, work.w, work.h, radius, false)
}
pub fn estimate(image: &ImageF) -> Meter {
    if image.n() == 0 {
        return Meter {
            haze: 0.,
            air: [1.; 3],
            flat: 0.,
        };
    }
    let work = image.fit_within(512);
    atmosphere(&work, &minimum(&work))
}
fn guided(input: &[f32], guide: &[f32], w: usize, h: usize, r: usize) -> (Map, Map) {
    let mean = |src: &[f32]| box_mean(src, w, h, r);
    let cross =
        |a: &[f32], b: &[f32]| mean(&a.iter().zip(b).map(|(p, q)| p * q).collect::<Vec<_>>());
    let mu = mean(guide);
    let signal = mean(input);
    let mut a = cross(guide, input);
    let mut b = cross(guide, guide);
    for i in 0..a.len() {
        let var = (b[i] - mu[i] * mu[i]).max(0.);
        a[i] = ((a[i] - mu[i] * signal[i]) / (var + 0.0025)).clamp(-0.4, 1.1);
        b[i] = signal[i] - a[i] * mu[i];
    }
    (
        Map {
            values: mean(&a),
            w,
            h,
        },
        Map {
            values: mean(&b),
            w,
            h,
        },
    )
}

/// Store only two bounded coefficient planes. The same estimate is usable at
/// every strength and across multiple masks, including on full-size RAW files.
pub(crate) struct Field {
    slope: Map,
    intercept: Map,
    air: [f32; 3],
    white: f32,
    rolloff: f32,
    fill: f32,
    cast: [f32; 3],
}

impl Field {
    pub(crate) fn new(img: &ImageF) -> Option<Self> {
        if img.w < 2 || img.h < 2 {
            return None;
        }
        let proxy = img.fit_within(1280);
        let (w, h) = (proxy.w, proxy.h);
        let mut low = minimum(&proxy);
        let meter = atmosphere(&proxy, &low);
        let air = meter.air;
        let white = luma(air);
        let guide = proxy.luma([0.2126, 0.7152, 0.0722]);
        for v in &mut low {
            *v = (*v / white).clamp(0., 0.91);
        }
        let r = ((w.min(h) as f32 * 0.025).round() as usize).clamp(2, 36);
        // Scenes photographed at dusk have a lower atmospheric luminance.
        // Limit the brightness loss rather than treating every grey as daylight.
        let mean = proxy
            .data
            .chunks_exact(3)
            .fold([0f64; 3], |c, p| {
                [c[0] + p[0] as f64, c[1] + p[1] as f64, c[2] + p[2] as f64]
            })
            .map(|v| (v / proxy.n() as f64) as f32);
        let ambient = luma(mean);
        let rolloff = 1. - smoothstep(0.28, 0.49, ambient);
        // When the whole scene is dim except for a diffuse backlight, avoid
        // underexposing the road or foreground. Discount bright spot lights.
        let backlight = (1. - smoothstep(0.34, 0.45, ambient))
            * smoothstep(0.09, 0.21, white - ambient)
            * (1. - smoothstep(0.62, 0.85, white))
            * smoothstep(0.22, 0.65, meter.haze);
        let fill = backlight * (white - ambient).clamp(0., 0.25) * 0.84;
        // A cool cast must be present in both air light and the image as a
        // whole. Limit compensation to veiled low-chroma pixels outside the sky.
        let strength_cast = smoothstep(0.012, 0.096, mean[2] - mean[0])
            * smoothstep(0.02, 0.09, air[2] - air[0])
            * smoothstep(0.35, 0.83, meter.haze);
        let cast = mean.map(|v| (ambient - v).clamp(-0.07, 0.055) * strength_cast);
        let (slope, intercept) = guided(&low, &guide, w, h, r);
        Some(Self {
            slope,
            intercept,
            air,
            white,
            rolloff,
            fill,
            cast,
        })
    }
    #[inline]
    pub(crate) fn pixel(&self, c: [f32; 3], u: f32, v: f32, strength: f32) -> [f32; 3] {
        let x = u * self.slope.w as f32 - 0.5;
        let y = v * self.slope.h as f32 - 0.5;
        let amount = (strength * 0.01).clamp(0., 1.) * 0.89;
        let air = self.air;
        let y0 = luma(c);
        let density = (self.slope.at(x, y) * y0 + self.intercept.at(x, y)).clamp(0., 0.9);
        // Bright smooth areas, sky, snow and near-neutral highlights
        // have little evidence for a meaningful dark-channel estimate.
        let neutral = 1. - smoothstep(0.10, 0.29, bright(c) - dark(c));
        let blue = smoothstep(0.015, 0.15, c[2] - c[0]) * smoothstep(0., 0.1, c[1] - c[0]);
        let sky = blue * smoothstep(0.42, 0.78, y0);
        let white_guard = smoothstep(0.72, 0.97, y0) * neutral;
        let guard = (1. - 0.86 * sky.max(white_guard)) * (1. - smoothstep(0.95, 0.998, bright(c)));
        let mist = amount * density * guard;
        let lift = (self.white - y0).max(0.) * self.rolloff * 0.46
            + self.fill * smoothstep(0.05, 0.22, y0);
        let bias = neutral * (1. - sky) * smoothstep(0.012, 0.085, c[2] - c[0]);
        let mut gain = mist.min(0.63) / (1. - mist.min(0.63));
        // Lower the gain at actual silhouettes instead of clipping the
        // restored channel to zero and introducing a coloured halo.
        for k in 0..3 {
            let d = c[k] - air[k] + lift + bias * self.cast[k];
            if d < 0. {
                gain = gain.min(0.91 * c[k] / (-d).max(1e-6));
            }
            if d > 0. {
                gain = gain.min(0.93 * (1. - c[k]) / d.max(1e-6));
            }
        }
        if gain <= 0. {
            return c;
        }
        std::array::from_fn(|k| clamp01(c[k] + (c[k] - air[k] + lift + bias * self.cast[k]) * gain))
    }
}

pub(crate) fn apply(img: &mut ImageF, strength: f32) {
    if !strength.is_finite() || strength <= 0. {
        return;
    }
    let Some(field) = Field::new(img) else {
        return;
    };
    let (w, h) = (img.w as f32, img.h as f32);
    img.par_rows_mut().enumerate().for_each(|(j, row)| {
        let v = (j as f32 + 0.5) / h;
        for (i, p) in row.chunks_exact_mut(3).enumerate() {
            let u = (i as f32 + 0.5) / w;
            let out = field.pixel([p[0], p[1], p[2]], u, v, strength);
            p.copy_from_slice(&out);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn chart(haze: f32) -> ImageF {
        let mut im = ImageF::new(233, 131);
        for i in 0..im.n() {
            let n = if i % 233 < 115 { 0.15 } else { 0.48 };
            let v = n + (i % 11) as f32 * 0.019;
            let c = [v * 0.62, v, v * 0.73];
            im.set(i, c.map(|x| x * (1. - haze) + 0.93 * haze));
        }
        for y in 0..22 {
            for x in 0..233 {
                im.set(y * 233 + x, [0.93; 3]);
            }
        }
        im
    }
    #[test]
    fn reduces_known_scattering_and_keeps_white_and_disabled_pixels() {
        let clean = chart(0.);
        let mut mist = chart(0.42);
        assert!(estimate(&mist).haze > estimate(&clean).haze);
        let old = mist.clone();
        apply(&mut mist, 0.);
        assert_eq!(mist.data, old.data);
        apply(&mut mist, 77.);
        let mae = |im: &ImageF| {
            im.data
                .iter()
                .zip(&clean.data)
                .map(|(x, y)| (x - y).abs())
                .sum::<f32>()
                / im.data.len() as f32
        };
        assert!(mae(&mist) < mae(&old) * 0.81);
        assert!((mist.get(23)[0] - old.get(23)[0]).abs() < 0.004);
        assert!(mist
            .data
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.).contains(v)));
    }
    #[test]
    fn no_crushed_shadows_or_shift_on_flat_whites() {
        for size in [(1, 1), (2, 3), (3, 2), (57, 48)] {
            let mut img = ImageF::from_vec(size.0, size.1, [1., 1., 1.].repeat(size.0 * size.1));
            apply(&mut img, 100.);
            assert!(img.data.iter().all(|&v| v == 1.));
        }
        let mut mist = chart(0.62);
        mist.set(10441, [0.005, 0.16, 0.07]);
        apply(&mut mist, 100.);
        assert!(mist.get(10441)[0] > 0.);
    }
}
