use super::{
    profile::{Calibrate, Matrix},
    Settings,
};
use crate::{color::smoothstep, io::ColorSpace};
use rawler::{
    imgop::{
        chromatic_adaption::bradford_adaption_matrix,
        develop::{Intermediate, ProcessingStep as Step, RawDevelop},
        matrix::{multiply, multiply_row1, pseudo_inverse, IDENTITY_MATRIX_3},
        sensor::SensorType,
        srgb::srgb_apply_gamma,
        xyz::{Illuminant, XYZ_TO_ADOBERGB_D65, XYZ_TO_PROFOTORGB_D50, XYZ_TO_SRGB_D65},
    },
    rawimage::RawPhotometricInterpretation,
    RawImage, RawImageData,
};
use rayon::prelude::*;

// Compare like-coloured sensels only. Estimate noise from second differences,
// then stop smoothing when a change is large relative to that noise level.
fn bayer(values: &mut [f32], width: usize, height: usize, amount: u8) {
    if amount == 0 || width < 7 || height < 7 {
        return;
    }
    let mut residuals = Vec::new();
    for y in (2..height - 2).step_by(13) {
        for x in (2..width - 2).step_by(13) {
            let i = y * width + x;
            let d = (2. * values[i] - values[i - 2] - values[i + 2])
                .abs()
                .min((2. * values[i] - values[i - 2 * width] - values[i + 2 * width]).abs());
            if values[i] < 0.96 && d.is_finite() {
                residuals.push(d);
            }
        }
    }
    if residuals.is_empty() {
        return;
    }
    let mid = residuals.len() / 2;
    let sigma =
        (*residuals.select_nth_unstable_by(mid, f32::total_cmp).1 * 1.15).clamp(0.001, 0.05);
    let source = values.to_vec();
    let t = amount as f32 * 0.01;
    values
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(y, row)| {
            if y < 2 || y >= height - 2 {
                return;
            }
            for x in 2..width - 2 {
                let i = y * width + x;
                let centre = source[i];
                let radius = 2.8 * sigma * (0.85 + centre.max(0.).sqrt());
                let mut sum = 0.;
                let mut weight = 1.;
                for offset in [2, width * 2, width * 2 - 2, width * 2 + 2] {
                    let a = source[i - offset] - centre;
                    let b = source[i + offset] - centre;
                    let slope = (a - b).abs() / radius;
                    let edge = 1. / (1. + slope * slope);
                    for diff in [a, b] {
                        let u = diff / radius;
                        let k = edge / (1. + u * u);
                        weight += k;
                        sum += diff * k;
                    }
                }
                row[x] = centre + t * sum / weight;
            }
        });
}

fn output(space: ColorSpace) -> Matrix {
    if space == ColorSpace::ProPhotoRgb {
        return IDENTITY_MATRIX_3;
    }
    let dst = match space {
        ColorSpace::DisplayP3 => [
            [2.493497, -0.931384, -0.402711],
            [-0.829489, 1.762664, 0.023625],
            [0.035846, -0.076172, 0.956885],
        ],
        ColorSpace::AdobeRgb => XYZ_TO_ADOBERGB_D65,
        _ => XYZ_TO_SRGB_D65,
    };
    let adapt = bradford_adaption_matrix(&Illuminant::D50, &Illuminant::D65);
    multiply(
        &multiply(&dst, &adapt),
        &pseudo_inverse(XYZ_TO_PROFOTORGB_D50),
    )
}

fn encode(space: ColorSpace, v: f32) -> f32 {
    let x = v.clamp(0., 1.);
    match space {
        ColorSpace::ProPhotoRgb => {
            if x < 1. / 512. {
                16. * x
            } else {
                x.powf(1. / 1.8)
            }
        }
        ColorSpace::AdobeRgb => x.powf(256. / 563.),
        _ => srgb_apply_gamma(x),
    }
}

/// Fill an isolated clipped channel only when adjacent unsaturated samples
/// support the ratio. A fully clipped patch contains no recoverable detail.
fn reconstruct(src: &[[f32; 3]], i: usize, w: usize, gains: [f32; 3], amount: f32) -> [f32; 3] {
    let p = src[i];
    let mut out = p;
    if amount <= 0. || p.iter().all(|&v| v < 0.955) {
        return p;
    }
    let x = i % w;
    let y = i / w;
    let h = src.len() / w;
    let reference = (0..3)
        .filter(|&c| p[c] > 0.025 && p[c] < 0.95)
        .max_by(|&a, &b| p[a].total_cmp(&p[b]));
    let Some(r) = reference else { return p };
    for c in 0..3 {
        if p[c] < 0.955 {
            continue;
        }
        let mut sum = 0.;
        let mut n = 0;
        for d in [1, 3, 7] {
            for (xx, yy) in [
                (x.saturating_sub(d), y),
                ((x + d).min(w - 1), y),
                (x, y.saturating_sub(d)),
                (x, (y + d).min(h - 1)),
            ] {
                let q = src[yy * w + xx];
                if q[c] > 0.4
                    && q[c] < 0.945
                    && q[r] > 0.03
                    && q[r] < 0.95
                    && (q[r] - p[r]).abs() < 0.26
                {
                    sum += q[c] / q[r];
                    n += 1;
                }
            }
        }
        if n > 0 {
            let reconstructed = (sum / n as f32 * p[r]).min(1.7);
            out[c] += amount * smoothstep(0.955, 1., p[c]) * (reconstructed - p[c]).max(0.);
        } else if gains[r] * p[r] > p[c] * gains[c] {
            out[c] += amount
                * 0.65
                * smoothstep(0.955, 1., p[c])
                * ((gains[r] * p[r] / gains[c]).min(1.55) - p[c]).max(0.);
        }
    }
    out
}
fn shoulder(p: [f32; 3], strength: f32) -> [f32; 3] {
    let peak = p[0].max(p[1]).max(p[2]);
    let knee = 1. - 0.42 * strength;
    if strength == 0. || peak <= knee {
        return p;
    }
    let d = peak - knee;
    let compressed = knee + d / (1. + d / (1. - knee));
    p.map(|v| v * compressed / peak)
}

pub(crate) fn develop(
    raw: &mut RawImage,
    settings: &Settings,
    dest: ColorSpace,
) -> Result<Intermediate, String> {
    settings.validate()?;
    if settings.neutral() && dest == ColorSpace::Srgb {
        return RawDevelop::default()
            .develop_intermediate(raw)
            .map_err(|e| format!("RAW 显影失败，{e}"));
    }
    let calibrate = Calibrate::new(raw, settings)?;
    let mut pipe = RawDevelop::default();
    pipe.steps
        .retain(|s| !matches!(s, Step::Calibrate | Step::WhiteBalance | Step::SRgb));
    if settings.denoise != 0 {
        if !matches!(&raw.photometric,RawPhotometricInterpretation::Cfa(cfg) if cfg.sensor==SensorType::Bayer && cfg.cfa.is_rgb())
            || raw.cpp != 1
        {
            return Err("传感器降噪只适用于 RGB Bayer 原片，请将 RAW 降噪设为 0".into());
        }
        raw.apply_scaling()
            .map_err(|e| format!("传感器黑白电平校正失败，{e}"))?;
        pipe.steps.retain(|s| *s != Step::Rescale);
        let RawImageData::Float(plane) = &mut raw.data else {
            return Err("无法读取传感器浮点数据".into());
        };
        if raw.width.checked_mul(raw.height) != Some(plane.len()) {
            return Err("RAW 尺寸异常".into());
        }
        bayer(plane, raw.width, raw.height, settings.denoise);
    }
    let Intermediate::ThreeColor(mut rgb) = pipe
        .develop_intermediate(raw)
        .map_err(|e| format!("RAW 去马赛克失败，{e}"))?
    else {
        return Err("此配置目前支持三色传感器，请恢复相机默认显影".into());
    };
    let w = rgb.dim().w;
    let gains = calibrate.gains;
    let ev = settings.exposure_ev.exp2();
    let t = settings.recovery as f32 * 0.01;
    let convert = output(dest);
    let reference = (t > 0.).then(|| rgb.pixels().to_vec());
    rgb.pixels_mut()
        .par_iter_mut()
        .enumerate()
        .for_each(|(i, p)| {
            let measured = reference
                .as_deref()
                .map_or(*p, |s| reconstruct(s, i, w, gains, t));
            let linear = std::array::from_fn(|k| measured[k] * gains[k] * ev);
            let wide = multiply_row1(&calibrate.to_pro, &linear).map(|x| x.max(0.));
            let toned = calibrate.profile(shoulder(wide, t));
            *p = multiply_row1(&convert, &toned).map(|v| encode(dest, v));
        });
    if rgb
        .pixels()
        .iter()
        .any(|p| p.iter().any(|v| !v.is_finite()))
    {
        return Err("相机配置产生了无效颜色".into());
    }
    Ok(Intermediate::ThreeColor(rgb))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_denoise_preserves_cfa_and_real_edges() {
        let mut src = (0..48 * 40)
            .map(|i| {
                let x = i % 48;
                let y = i / 48;
                0.08 + 0.08 * ((x % 2) + 2 * (y % 2)) as f32 + if x >= 24 { 0.4 } else { 0. }
            })
            .collect::<Vec<_>>();
        let clean = src.clone();
        bayer(&mut src, 48, 40, 100);
        assert_eq!(clean, src);
        for (i, x) in src.iter_mut().enumerate() {
            *x += ((i * 19 % 47) as f32 - 23.) * 0.0003;
        }
        let error = |v: &[f32]| {
            v.iter()
                .zip(&clean)
                .map(|(a, b)| (a - b).abs())
                .sum::<f32>()
        };
        let before = error(&src);
        bayer(&mut src, 48, 40, 90);
        assert!(error(&src) < before * 0.93);
    }
    #[test]
    fn only_clipped_channels_are_reconstructed_and_highlights_are_monotone() {
        let mut pixels = vec![[0.9, 0.6, 0.4]; 25];
        pixels[12] = [1., 0.8, 0.4];
        let out = reconstruct(&pixels, 12, 5, [1.; 3], 1.);
        assert!((out[0] - 1.2).abs() < 0.001 && out[1..] == pixels[12][1..]);
        assert_eq!(reconstruct(&[[1.; 3]], 0, 1, [1.; 3], 1.), [1.; 3]);
        let mut last = 0.;
        for i in 0..256 {
            let v = shoulder([i as f32 / 100.; 3], 1.)[0];
            assert!(v >= last && v <= 1.);
            last = v;
        }
    }
    #[test]
    fn d50_primary_conversion_maps_white_and_retains_wide_chroma() {
        for space in [
            ColorSpace::Srgb,
            ColorSpace::DisplayP3,
            ColorSpace::ProPhotoRgb,
            ColorSpace::AdobeRgb,
        ] {
            let white = multiply_row1(&output(space), &[1.; 3]);
            assert!(
                white.iter().all(|x| (x - 1.).abs() < 0.002),
                "{space:?} {white:?}"
            );
        }
        let colour = [0.15, 0.75, 0.15];
        assert!(multiply_row1(&output(ColorSpace::Srgb), &colour)
            .iter()
            .any(|v| *v < 0.));
        assert_eq!(
            multiply_row1(&output(ColorSpace::ProPhotoRgb), &colour),
            colour
        );
    }
}
