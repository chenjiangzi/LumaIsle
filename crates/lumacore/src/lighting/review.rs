//! Matched-area CIE L* and loss-of-depth checks adapted from
//! Nan20000515/Photoshop-Retouch-Skill (depth.swift, palette.swift),
//! bd8eaa718e75f746a331faec6269c13f5c9a9a4e, Copyright (c) 2026 Nan20000515.
//! See licenses/Photoshop-Retouch-Skill-MIT.txt. No platform scripts run here.
use crate::{color::srgb_to_linear, image::ImageF};

#[derive(Debug, Clone, Copy)]
pub struct Patch {
    pub lstar: f32,
    pub noisy: bool,
    pub clipped: bool,
}

pub fn patch(img: &ImageF, xy: [usize; 2], radius: usize) -> Patch {
    let x = xy[0].min(img.w.saturating_sub(1));
    let y = xy[1].min(img.h.saturating_sub(1));
    let r = radius.clamp(1, 64);
    let mut values = Vec::with_capacity((2 * r + 1).pow(2));
    let mut clipped = 0;
    for j in y.saturating_sub(r)..(y + r + 1).min(img.h) {
        for i in x.saturating_sub(r)..(x + r + 1).min(img.w) {
            let rgb = img.get(j * img.w + i);
            clipped += usize::from(rgb.iter().any(|v| *v <= 3. / 255. || *v >= 252. / 255.));
            let [r, g, b] = rgb.map(srgb_to_linear);
            let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            values.push(if lum > 0.008856 {
                116. * lum.cbrt() - 16.
            } else {
                903.3 * lum
            });
        }
    }
    if values.is_empty() {
        return Patch {
            lstar: 0.,
            noisy: true,
            clipped: false,
        };
    }
    let n = values.len() / 2;
    let lstar = *values.select_nth_unstable_by(n, f32::total_cmp).1;
    for v in &mut values {
        *v = (*v - lstar).abs();
    }
    let noisy = *values.select_nth_unstable_by(n, f32::total_cmp).1 > 4.;
    Patch {
        lstar,
        noisy,
        clipped: clipped * 10 > values.len(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Uncertain,
    Reversed,
    Compressed,
    Stable,
}

/// Same positions in both images. Sort by the unlit version only, so an
/// inversion in the edited image cannot be hidden by re-sorting it.
pub fn contrast(points: [[Patch; 2]; 3]) -> Check {
    let mut pairs = points;
    pairs.sort_by(|a, b| b[0].lstar.total_cmp(&a[0].lstar));
    if points.iter().flatten().any(|p| p.noisy || p.clipped)
        || pairs[0][0].lstar - pairs[2][0].lstar < 8.
        || (0..2).any(|i| pairs[i][0].lstar - pairs[i + 1][0].lstar < 1.)
    {
        return Check::Uncertain;
    }
    let mut result = Check::Stable;
    for (a, b) in [(0, 2), (0, 1), (1, 2)] {
        let before = pairs[a][0].lstar - pairs[b][0].lstar;
        let after = pairs[a][1].lstar - pairs[b][1].lstar;
        if after <= 0. {
            return Check::Reversed;
        }
        if before - after >= 3. && after < 0.85 * before {
            result = Check::Compressed;
        }
    }
    result
}

#[derive(Clone, Debug, Default)]
pub struct Targets {
    pub positions: Vec<[usize; 2]>,
    pub bounds: Option<[f32; 4]>,
    pub radius: usize,
}

pub fn targets(img: &ImageF, nose: Option<[f32; 2]>) -> Targets {
    let mut t = Targets {
        radius: (img.w.min(img.h) / 160).clamp(2, 8),
        ..Default::default()
    };
    let (Some(path), Some(mesh)) = (
        crate::face::default_model(),
        crate::facemesh::default_model(),
    ) else {
        return t;
    };
    let Ok(faces) = crate::face::detect_faces(img, &path) else {
        return t;
    };
    let Some(idx) = super::face::choose(&faces, nose) else {
        return t;
    };
    let [x, y, w, h] = faces[idx].bbox;
    if faces[idx].score < 0.70 || w * img.w as f32 <= 32. {
        return t;
    }
    t.bounds = Some([x, y, w, h]);
    let Ok(lm) = crate::facemesh::landmarks(img, faces[idx].bbox, &mesh) else {
        return t;
    };
    if lm.len() < 468 {
        return t;
    }
    t.radius = ((w * img.w as f32 * 0.025).round() as usize).clamp(2, 12);
    let boxes = faces.iter().map(|f| f.bbox).collect::<Vec<_>>();
    let mut samples = Vec::new();
    // Avoid the most reflective tip of the nose, nostrils, the eyes and lips.
    for n in [
        50, 280, 101, 330, 117, 346, 151, 108, 337, 6, 205, 425, 200, 116, 345,
    ] {
        let [u, v] = lm[n];
        if crate::people::detail_guard(faces[idx].bbox, &boxes, idx, u, v) < 0.8 {
            continue;
        }
        let pos = [(u * img.w as f32) as usize, (v * img.h as f32) as usize];
        let pt = patch(img, pos, t.radius);
        if !pt.clipped && !pt.noisy {
            samples.push((pos, pt.lstar));
        }
    }
    samples.sort_by(|a, b| b.1.total_cmp(&a.1));
    if samples.len() >= 3 {
        let distant = |a: [usize; 2], b: [usize; 2]| {
            a[0].abs_diff(b[0]).max(a[1].abs_diff(b[1])) > t.radius * 2
        };
        let (first, high) = samples[0];
        let (last, low) = samples[samples.len() - 1];
        if distant(first, last) {
            let middle = samples
                .iter()
                .filter(|(pos, _)| distant(*pos, first) && distant(*pos, last))
                .min_by(|a, b| {
                    (a.1 - (high + low) * 0.5)
                        .abs()
                        .total_cmp(&(b.1 - (high + low) * 0.5).abs())
                });
            if let Some((mid, _)) = middle {
                t.positions = vec![first, *mid, last];
            }
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    fn compare(pre: [f32; 3], post: [f32; 3]) -> Check {
        contrast(std::array::from_fn(|i| {
            [pre[i], post[i]].map(|lstar| Patch {
                lstar,
                noisy: false,
                clipped: false,
            })
        }))
    }
    #[test]
    fn contrast_alerts_are_local_and_order_independent() {
        let a = [82., 55., 26.];
        assert_eq!(compare(a, a), Check::Stable);
        assert_eq!(compare(a, [81., 57., 48.]), Check::Compressed);
        assert_eq!(compare([26., 82., 55.], [40., 74., 33.]), Check::Reversed);
        assert_eq!(compare([45., 44., 43.], a), Check::Uncertain);
    }
    #[test]
    fn corners_clipping_and_outliers() {
        let mut im = ImageF::from_vec(9, 9, vec![0.5; 243]);
        im.set(40, [1.; 3]);
        let p = patch(&im, [4, 4], 2);
        assert!(!p.clipped && !p.noisy && (p.lstar - 53.39).abs() < 0.1);
        im.set(0, [0.; 3]);
        assert!(patch(&im, [0, 0], 1).clipped);
    }
}
