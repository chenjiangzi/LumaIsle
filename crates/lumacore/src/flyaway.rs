//! Strands on the background side of a hair boundary. The semantic mask
//! localizes a head; neighbouring colours determine what to reconstruct.
use crate::{
    color::smoothstep,
    image::{clamp01, ImageF},
    skin::luma,
};
use rayon::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Evaluate the expensive filter only on tiles within reach of the hair.
/// The guard is coarse by design: the original RGB image locates each line.
pub(crate) fn refine_guarded(
    img: &ImageF,
    person: &[f32],
    zone: &(dyn Fn(f32, f32) -> f32 + Sync),
    strength: f32,
    faces: &[[f32; 4]],
) -> Option<ImageF> {
    let (w, h) = (img.w, img.h);
    if w < 32 || h < 32 || person.len() != img.n() || strength <= 0. {
        return None;
    }
    // Full-size lettering and JPEG ringing can resemble strands. Require
    // corroboration at a portrait-viewing scale before touching fine pixels.
    // Keep the original image for colour samples and the final blend.
    let consensus = if w.max(h) > 1600 {
        let preview = img.fit_within(1600);
        let (pw, ph) = (preview.w, preview.h);
        let sx = w as f32 / pw as f32;
        let sy = h as f32 / ph as f32;
        let mut matte = vec![0.; preview.n()];
        for y in 0..ph {
            let j = (((y as f32 + 0.5) * sy) as usize).min(h - 1);
            for x in 0..pw {
                let i = (((x as f32 + 0.5) * sx) as usize).min(w - 1);
                matte[y * pw + x] = person[j * w + i];
            }
        }
        let coarse = refine_at_scale(
            &preview,
            &matte,
            &|x, y| zone(x * sx, y * sy),
            strength,
            faces,
            None,
        )?;
        let mut keep = vec![false; preview.n()];
        for i in 0..preview.n() {
            let (a, b) = (preview.get(i), coarse.get(i));
            if (0..3).all(|n| (a[n] - b[n]).abs() < 0.55 / 255.) {
                continue;
            }
            let (x, y) = (i % pw, i / pw);
            for row in y.saturating_sub(2)..(y + 3).min(ph) {
                keep[row * pw + x.saturating_sub(2)..row * pw + (x + 3).min(pw)].fill(true);
            }
        }
        Some((pw, ph, keep))
    } else {
        None
    };
    refine_at_scale(img, person, zone, strength, faces, consensus.as_ref())
}

fn refine_at_scale(
    img: &ImageF,
    person: &[f32],
    zone: &(dyn Fn(f32, f32) -> f32 + Sync),
    strength: f32,
    faces: &[[f32; 4]],
    consensus: Option<&(usize, usize, Vec<bool>)>,
) -> Option<ImageF> {
    let (w, h) = (img.w, img.h);
    if w < 32 || h < 32 {
        return None;
    }
    let tile = (w.max(h) / 120).clamp(4, 30);
    // The minimum tile size should not let the search spill across a
    // thumbnail. Keep the taper stable in image coordinates.
    let reach = (w.max(h) / (13 * tile)).clamp(6, 9);
    let reach_sq = (reach * reach) as f32;
    let (tw, th) = (w.div_ceil(tile), h.div_ceil(tile));
    let mut near = vec![0u8; tw * th];
    for ty in 0..th {
        for tx in 0..tw {
            let x = (tx * tile + tile / 2).min(w - 1);
            let y = (ty * tile + tile / 2).min(h - 1);
            if zone(x as f32 + 0.5, y as f32 + 0.5) < 0.36 {
                continue;
            }
            for j in ty.saturating_sub(reach)..(ty + reach + 1).min(th) {
                for i in tx.saturating_sub(reach)..(tx + reach + 1).min(tw) {
                    let d = (tx.abs_diff(i).pow(2) + ty.abs_diff(j).pow(2)) as f32;
                    if d <= reach_sq {
                        let val = ((1. - smoothstep(23., reach_sq + 5., d)) * 255.) as u8;
                        near[j * tw + i] = near[j * tw + i].max(val);
                    }
                }
            }
        }
    }
    if near.iter().all(|a| *a == 0) {
        return None;
    }
    let radius = (w.max(h) / 810 + 3).clamp(3, 9);
    let margin = (radius * 2 + 5).max(12);
    let mut out = img.clone();
    let directions = [
        (1isize, 0isize),
        (0, 1),
        (1, 1),
        (1, -1),
        (2, 1),
        (1, 2),
        (2, -1),
        (1, -2),
    ];
    let changed = AtomicUsize::new(0);
    let diff = |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| (a[i] - b[i]).abs()).fold(0.0, f32::max);
    out.par_rows_mut().enumerate().for_each(|(y, row)| {
        if y < margin || y + margin >= h {
            return;
        }
        let mut n = 0;
        for (x, px) in row.chunks_exact_mut(3).enumerate() {
            let location = near[(y / tile) * tw + x / tile];
            if location == 0 || x < margin || x + margin >= w {
                continue;
            }
            if let Some((pw, ph, allowed)) = consensus {
                let u = (2 * x + 1) * pw / (2 * w);
                let v = (2 * y + 1) * ph / (2 * h);
                if !allowed[v * pw + u] {
                    continue;
                }
            }
            let k = y * w + x;
            let nx = (x as f32 + 0.5) / w as f32;
            let ny = (y as f32 + 0.5) / h as f32;
            if faces.iter().any(|&[l, t, r, b]| {
                nx >= l - 0.05 * r && nx <= l + 1.05 * r && ny >= t - 0.05 * b && ny <= t + 1.05 * b
            }) {
                continue;
            }
            if person[k] > 0.83 {
                continue;
            }
            let orig = img.get(k);
            let center = luma(orig);
            if center > 0.965 {
                continue;
            }
            let mut score = 0.0f32;
            let mut target = orig;
            for &(dx, dy) in &directions {
                let step = dx + dy * w as isize;
                let along = dx * w as isize - dy;
                let unit = dx.abs().max(dy.abs()) as usize;
                for radius in [1usize, 2, radius.div_ceil(unit)] {
                    let d = step * radius as isize;
                    let i = k as isize;
                    let a = (i - d) as usize;
                    let b = (i + d) as usize;
                    if person[a].max(person[b]) > 0.32 {
                        continue;
                    }
                    let (l, r) = (img.get(a), img.get(b));
                    let value = luma(l).min(luma(r)) - center;
                    if value < 0.008 || diff(l, r) > 0.11 {
                        continue;
                    }
                    let flank = diff(img.get((i - d - step) as usize), l)
                        .max(diff(img.get((i + d + step) as usize), r));
                    let regular = (1. - smoothstep(0.017, 0.11, flank.max(diff(l, r))))
                        * smoothstep(0.008, 0.030, value);
                    if regular <= score {
                        continue;
                    }
                    // Reject isolated specks and the tips of broad occluders.
                    let support = |t: isize| {
                        let j = i + t * along;
                        let center = luma(img.get(j as usize));
                        let a = luma(img.get((j - d) as usize));
                        let b = luma(img.get((j + d) as usize));
                        smoothstep(0.004, 0.019, a.min(b) - center)
                    };
                    let continuity =
                        (support(-1) + support(1) + 0.45 * (support(-2) + support(2))) / 2.9;
                    // The sampled background must also continue in both
                    // tangent directions. This avoids bridging empty space
                    // between two white letters or across a patterned collar.
                    let around = |j: isize, colour: [f32; 3]| {
                        diff(img.get((j + 2 * along) as usize), colour)
                            .max(diff(img.get((j - 2 * along) as usize), colour))
                    };
                    let busy = around(i - d, l).max(around(i + d, r));
                    // Keep high-contrast text, seams and busy backgrounds.
                    // A strand normally crosses one continuous background,
                    // whereas printed lettering alternates dark/light/dark.
                    let far = d + 3 * step;
                    let flat = diff(img.get((i - far) as usize), l)
                        .max(diff(img.get((i + far) as usize), r));
                    if flat > 0.17 || (value > 0.30 && (flat > 0.068 || busy > 0.08)) {
                        continue;
                    }
                    let mut neighbours = 0;
                    let skirt = radius.max(3) as isize + 2;
                    for (a, b) in [
                        (-1, -1),
                        (-1, 0),
                        (-1, 1),
                        (0, -1),
                        (0, 1),
                        (1, -1),
                        (1, 0),
                        (1, 1),
                    ] {
                        let nearby = img.get((i + skirt * (a + b * w as isize)) as usize);
                        if diff(l, nearby) < 0.11 {
                            neighbours += 1;
                        }
                    }
                    if neighbours < 5 {
                        continue;
                    }
                    // Distant and faint strands need stronger support along
                    // their tangent. A smooth flank alone is not evidence of hair.
                    let faint = value < 0.065 || location < 200;
                    let directional = if faint {
                        let span = if unit == 1 { 4 } else { 3 };
                        let extension = (support(-span) + support(span)) * 0.5;
                        smoothstep(0.33, 0.78, 0.78 * continuity + 0.22 * extension)
                    } else {
                        smoothstep(0.24, 0.77, continuity)
                    };
                    let confidence = regular
                        * directional
                        * (1. - smoothstep(0.04, 0.22, busy))
                        * (1. - smoothstep(0.04, 0.165, flat));
                    if confidence > score {
                        target = std::array::from_fn(|c| (l[c] + r[c]) * 0.5);
                        score = confidence;
                    }
                }
            }
            if score <= 0. {
                continue;
            }
            // White lettering on a dark sign can look like a fine valley
            // between two equal highlights. Check a second, wider ring.
            let light = luma(target);
            if light > 0.78 || faces.is_empty() || light - center < 0.065 {
                let stride = (margin.min(22) / 4).max(1);
                let dark_limit = if light > 0.78 {
                    light - 0.27
                } else {
                    light - 0.14
                };
                let mut darker = 0;
                let mut brighter = 0;
                for dy in 0..9 {
                    for dx in 0..9 {
                        let p = luma(img.get(
                            (y + dy * stride - 4 * stride) * w + x + dx * stride - 4 * stride,
                        ));
                        darker += usize::from(p < dark_limit);
                        brighter += usize::from(p > light + 0.14);
                    }
                }
                if (light > 0.78 && darker >= 14)
                    || (faces.is_empty() && darker + brighter >= 10)
                    || (light - center < 0.065 && brighter >= 2)
                {
                    continue;
                }
            }
            let protection = (1. - smoothstep(0.24, 0.83, person[k]))
                * (1. - smoothstep(0.44, 0.94, zone(x as f32 + 0.5, y as f32 + 0.5)));
            // Lift only high-confidence strands. A low-confidence edge
            // keeps the conservative response used on seams and lettering.
            let slider = strength.clamp(0., 1.);
            let confidence = score * protection * (location as f32 / 255.);
            let response = slider * (0.94 + 0.31 * smoothstep(0.60, 0.94, confidence));
            let mix = confidence * response.min(1.);
            if mix < 0.015 || (faces.is_empty() && confidence < 0.48) {
                continue;
            }
            for c in 0..3 {
                px[c] = clamp01(orig[c] + (target[c] - orig[c]) * mix);
            }
            n += 1;
        }
        changed.fetch_add(n, Ordering::Relaxed);
    });
    (changed.load(Ordering::Relaxed) > 0).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn do_not_brighten_the_gap_between_white_letter_strokes() {
        let mut im = ImageF::from_vec(120, 96, [0.23; 3].repeat(120 * 96));
        for y in 24..62 {
            for x in 34..41 {
                if x != 37 {
                    im.set(y * 120 + x, [1.; 3]);
                }
            }
        }
        let zone = |x: f32, _: f32| if x > 42. { 1. } else { 0. };
        let result = refine_guarded(&im, &vec![0.; im.n()], &zone, 1., &[]);
        assert!(result.is_none_or(|a| a.data == im.data));
    }
    #[test]
    fn full_resolution_gate_never_writes_outside_supported_pixels() {
        let (w, h) = (224, 120);
        let mut src = ImageF::from_vec(w, h, [0.56; 3].repeat(w * h));
        let zone = |x: f32, _| if x > 88. { 1. } else { 0. };
        let mut keep = vec![false; 112 * 60];
        for j in 27..98 {
            src.set(j * w + 75, [0.32; 3]);
            if j < 60 {
                keep[(j / 2) * 112 + 37] = true;
            }
        }
        let out = refine_at_scale(
            &src,
            &vec![0.; src.n()],
            &zone,
            1.,
            &[],
            Some(&(112, 60, keep)),
        )
        .unwrap();
        assert!(out.get(45 * w + 75)[0] > 0.38);
        assert_eq!(out.get(75 * w + 75), src.get(75 * w + 75));
    }
    #[test]
    fn a_faint_strand_on_plain_backdrop_survives_direction_checks() {
        let mut im = ImageF::from_vec(256, 128, [0.62; 3].repeat(256 * 128));
        for y in 24..92 {
            im.set(y * 256 + 89, [0.58; 3]);
        }
        im.set(70 * 256 + 94, [0.58; 3]);
        let out = refine_guarded(
            &im,
            &vec![0.; im.n()],
            &|x, _| if x > 104. { 1. } else { 0. },
            0.72,
            &[],
        )
        .unwrap();
        assert!(out.get(43 * 256 + 89)[0] > 0.604);
        assert_eq!(out.get(70 * 256 + 94), im.get(70 * 256 + 94));
    }
    #[test]
    fn protect_faint_printing_on_a_bright_stroke() {
        let mut im = ImageF::from_vec(160, 120, [0.15; 3].repeat(160 * 120));
        for y in 17..89 {
            for x in 52..65 {
                let pixel = if x == 58 { 0.79 } else { 0.95 };
                im.set(160 * y + x, [pixel; 3]);
            }
        }
        let out = refine_guarded(
            &im,
            &vec![0.; im.n()],
            &|x, _| if x > 65. { 1. } else { 0. },
            1.,
            &[],
        );
        assert!(out.is_none_or(|a| a.data == im.data));
    }
    #[test]
    fn strands_are_distinguished_from_face_clothing_edges_and_specks() {
        let mut image = ImageF::from_vec(170, 120, [0.77, 0.78, 0.8].repeat(170 * 120));
        let mut matte = vec![0.; 170 * 120];
        for y in 0..120 {
            for x in 0..170 {
                if (60..116).contains(&x) {
                    matte[y * 170 + x] = 1.;
                }
                if x == 55 || x == 12 || x == 77 || (119..135).contains(&x) || x == 48 && y == 60 {
                    image.set(y * 170 + x, [0.09; 3]);
                }
            }
        }
        let zone = |x: f32, y: f32| {
            if (60.0..116.0).contains(&x) && y < 60. {
                1.
            } else {
                0.
            }
        };
        let out = refine_guarded(&image, &matte, &zone, 1., &[]).unwrap();
        assert!(out.get(41 * 170 + 55)[0] > 0.62);
        let protected =
            refine_guarded(&image, &matte, &zone, 1., &[[0.25, 0.2, 0.18, 0.22]]).unwrap();
        assert_eq!(protected.get(41 * 170 + 55), image.get(41 * 170 + 55));
        for i in 0..image.n() {
            if i % 170 != 55 || i / 170 > 85 {
                assert_eq!(image.get(i), out.get(i));
            }
        }
        assert!(refine_guarded(&image, &matte, &|_, _| 0., 1., &[]).is_none());
    }
}
