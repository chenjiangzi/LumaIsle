//! User-selected thin line repair for stray hairs crossing fabric, lenses
//! or the cheek. The automatic background-only cleaner remains independent.
//! Compute weights on the untouched input. A small row ring delays writes
//! until later rows can no longer sample a modified pixel.
use super::{Action, ImageF, Prepared};
use crate::{color::smoothstep, image::clamp01, skin::luma};
use rayon::prelude::*;
use std::collections::VecDeque;

const DIRECTIONS: [(isize, isize); 8] = [
    (1, 0),
    (0, 1),
    (1, 1),
    (1, -1),
    (2, 1),
    (1, 2),
    (1, -2),
    (2, -1),
];

/// Protect high-contrast strokes on signs. On a thin strand the surrounding
/// surface should continue beyond the two immediate flanks.
fn isolated(
    img: &ImageF,
    x: usize,
    y: usize,
    target: [f32; 3],
    source: [f32; 3],
    reach: usize,
) -> bool {
    let base = luma(target);
    let mid = luma(source);
    // Clipped red over warm skin makes tiny changes in the other channels
    // look like hairs. Keep specular highlights and skin folds unless a
    // clearly dark line cuts across them.
    let warm = |c: [f32; 3]| c[0] > 0.94 && c[0] > c[1] && c[1] > c[2] && c[0] - c[2] > 0.08;
    if (warm(target) || warm(source)) && source[0] > 0.68 && target[0] > 0.68 {
        return false;
    }
    let step = ((reach + 6) / 4).max(1);
    let mut matching = 0;
    let mut sum = 0.;
    let mut squared = 0.;
    let mut low = 0;
    let mut high = 0;
    for row in 0..9 {
        for col in 0..9 {
            let v = luma(img.get((y + row * step - 4 * step) * img.w + x + col * step - 4 * step));
            sum += v;
            squared += v * v;
            matching += usize::from((v - base).abs() < 0.10);
            low += usize::from(v < base - 0.19);
            high += usize::from(v > base + 0.19);
        }
    }
    // Sparse tests can miss narrow type and jewellery. Compare local
    // contrast at a second spacing before replacing a bright stroke.
    let variance = squared / 81. - (sum / 81.).powi(2);
    if variance > 0.155 * 0.155 {
        return false;
    }
    if high > 0 && low > 0 && high + low >= 12 {
        return false;
    }
    if high + low >= 15 || (base.max(mid) > 0.81 && high + low >= 10) {
        return false;
    }
    if matching < 54 || ((base - mid).abs() >= 0.27 && matching < 65) {
        return false;
    }
    if base.max(mid) > 0.8 || variance > 0.008 {
        let gap = ((reach + 7) / 6).clamp(1, 3);
        let mut extremes = 0;
        for row in 0..13 {
            for col in 0..13 {
                let v = luma(img.get((y + row * gap - 6 * gap) * img.w + x + col * gap - 6 * gap));
                if (v - base).abs() > 0.39 {
                    extremes += 1;
                    if extremes > 15 {
                        return false;
                    }
                }
            }
        }
    }
    true
}

fn face_zones(img: &ImageF) -> Result<Vec<([f32; 2], f32, f32)>, String> {
    let Some(det) = crate::face::default_model() else {
        return Ok(Vec::new());
    };
    let mut guards = Vec::new();
    for face in crate::face::detect_faces(&img.fit_within(1280), &det)?
        .iter()
        .take(24)
    {
        let [_, _, w, h] = face.bbox;
        for i in [0usize, 1, 3, 4] {
            let [x, y] = face.landmarks[i];
            let mouth = i >= 3;
            let centre = [x * img.w as f32, y * img.h as f32];
            let rx = if mouth { 0.248 } else { 0.228 };
            let ry = if mouth { 0.126 } else { 0.139 };
            guards.push((
                centre,
                (rx * w * img.w as f32).max(3.),
                (ry * h * img.h as f32).max(3.),
            ));
        }
    }
    Ok(guards)
}

fn restore(img: &ImageF, x: usize, y: usize, reach: usize) -> Option<([f32; 3], f32)> {
    let i = (y * img.w + x) as isize;
    let pixel = |offset: isize| img.get((i + offset) as usize);
    let source = pixel(0);
    let level = luma(source);
    let mut correction = source;
    let mut best = 0.;
    for (dx, dy) in DIRECTIONS {
        let u = dx + dy * img.w as isize;
        let v = dx * img.w as isize - dy;
        let max = reach.div_ceil(dx.unsigned_abs().max(dy.unsigned_abs()));
        for d in [1, 2, max.div_ceil(2), max] {
            let r = u * d as isize;
            let (a, b) = (pixel(-r), pixel(r));
            let delta = (luma(a) + luma(b)) * 0.5 - level;
            let sign = delta.signum();
            if delta.abs() < 0.009
                || sign * (luma(a) - level) < 0.005
                || sign * (luma(b) - level) < 0.005
            {
                continue;
            }
            let gradient = (0..3).map(|c| (a[c] - b[c]).abs()).fold(0f32, f32::max);
            if gradient > 0.18 {
                continue;
            }
            let plateau = (luma(pixel(r + u)) - luma(b))
                .abs()
                .max((luma(pixel(-r - u)) - luma(a)).abs());
            if plateau > 0.15 {
                continue;
            }
            let line = |n: isize| {
                let t = v * n;
                let mid = luma(pixel(t));
                let left = (luma(pixel(t - r)) - mid) * sign;
                let right = (luma(pixel(t + r)) - mid) * sign;
                smoothstep(0.003, 0.023, left.min(right))
            };
            let support = (line(1) + line(-1) + 0.5 * line(2) + 0.5 * line(-2)) / 3.;
            // Require continuity on both sides of the centre sample.
            // Freckles, pores and highlights rarely meet this condition.
            let continuity = (line(1) + line(2) + line(3)).min(line(-1) + line(-2) + line(-3));
            // A low-contrast hair can vanish for one pixel against the
            // background. Keep those gaps, but reject isolated one-pixel dots.
            let matching = if delta.abs() < 0.14 && level < 0.75 {
                smoothstep(0.03, 0.71, continuity)
            } else {
                smoothstep(0.42, 1.62, continuity)
            };
            let weight = matching
                * smoothstep(0.25, 0.78, support)
                * smoothstep(0.009, 0.044, delta.abs())
                * (1. - smoothstep(0.055, 0.18, gradient))
                * (1. - smoothstep(0.055, 0.15, plateau));
            if weight > best {
                best = weight;
                correction = std::array::from_fn(|c| {
                    // Continue weak texture without borrowing colour from
                    // the opposite side of a high-contrast boundary.
                    let cross = (a[c] + b[c]) * 0.5;
                    let flank = 0.5 * (pixel(-r - u)[c] + pixel(r + u)[c]);
                    clamp01(cross + (cross - flank).clamp(-0.011, 0.011) * 0.4)
                });
            }
        }
    }
    (best > 0.025 && isolated(img, x, y, correction, source, reach)).then_some((correction, best))
}

pub(super) fn repair(
    img: &mut ImageF,
    layers: &mut Vec<Prepared>,
    person: Option<&[f32]>,
) -> Result<(), String> {
    let guards = face_zones(img)?;
    let (w, h) = (img.w, img.h);
    let reach = (w.max(h) / 520 + 3).clamp(3, 13);
    let pad = reach + 7;
    if w > pad * 2 && h > pad * 2 {
        let mut pending = VecDeque::new();
        let brushes = layers
            .iter()
            .filter(|layer| layer.action == Action::Strands)
            .collect::<Vec<_>>();
        // Only changed pixels within 48 rows and the look-ahead are staged.
        for at in (pad..h - pad).step_by(48) {
            let end = (at + 48).min(h - pad);
            let batch: Vec<_> = (at..end)
                .into_par_iter()
                .map(|y| {
                    let mut row = vec![];
                    for x in pad..w - pad {
                        let k = y * w + x;
                        let source = img.get(k);
                        let matte = person.map_or(0., |m| m[k]);
                        let strength = brushes
                            .iter()
                            .map(|layer| {
                                layer.weight(x as f32 + 0.5, y as f32 + 0.5, matte, source)
                                    * layer.opacity
                            })
                            .fold(0., f32::max);
                        if strength <= 0. {
                            continue;
                        }
                        if guards.iter().any(|&([u, v], rx, ry)| {
                            ((x as f32 + 0.5 - u) / rx).powi(2)
                                + ((y as f32 + 0.5 - v) / ry).powi(2)
                                < 1.
                        }) {
                            continue;
                        }
                        if let Some((replacement, weight)) = restore(img, x, y, reach) {
                            let mix = (strength * weight).min(1.);
                            row.push((
                                k,
                                std::array::from_fn(|c| {
                                    source[c] + (replacement[c] - source[c]) * mix
                                }),
                            ));
                        }
                    }
                    (y, row)
                })
                .collect();
            pending.extend(batch);
            while pending
                .front()
                .is_some_and(|(y, _)| y + pad < end || end == h - pad)
            {
                if let Some((_, row)) = pending.pop_front() {
                    for (i, rgb) in row {
                        img.set(i, rgb);
                    }
                }
            }
        }
    }
    layers.retain(|layer| layer.action != Action::Strands);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::{BrushStroke, LocalLayer, Shape};
    #[test]
    fn clipped_warm_highlights_are_not_strands() {
        let skin = [1., 0.91, 0.8];
        let raw = ImageF::from_vec(80, 80, skin.repeat(6400));
        assert!(!isolated(&raw, 40, 40, skin, [1., 0.97, 0.95], 5));
        assert!(isolated(&raw, 40, 40, skin, [0.25, 0.18, 0.16], 5));
    }
    #[test]
    fn isolated_glint_is_not_repaired_as_a_strand() {
        let mut img = ImageF::from_vec(80, 80, [0.47; 3].repeat(6400));
        img.set(40 * 80 + 40, [0.89; 3]);
        img.set(40 * 80 + 41, [0.88; 3]);
        assert!(restore(&img, 40, 40, 5).is_none());
    }
    #[test]
    fn bright_sign_stripes_and_shared_boundaries_are_not_thin_hairs() {
        let mut im = ImageF::from_vec(130, 96, [0.25; 3].repeat(130 * 96));
        for y in 15..81 {
            for x in 45..65 {
                if x != 56 {
                    im.set(y * 130 + x, [0.96; 3]);
                }
            }
        }
        assert!(!isolated(&im, 44, 53, [0.96; 3], [0.25; 3], 5));
        assert!(restore(&im, 44, 54, 5).is_none());
    }
    #[test]
    fn two_polarities_remain_local_and_do_not_bleed_across_bands() {
        let mut base = ImageF::from_vec(171, 233, [0.58, 0.49, 0.36].repeat(171 * 233));
        for y in 12..219 {
            for (x, v) in [(35, 0.28), (61, 0.92), (139, 0.25)] {
                base.set(y * 171 + x, [v; 3]);
            }
        }
        let layer = LocalLayer {
            shape: Shape::Rectangle,
            action: Action::Strands,
            outline: vec![[10., 4.], [63., 89.]],
            ..Default::default()
        };
        let after = crate::local::apply(&base, &[layer], None, &mut None)
            .unwrap()
            .unwrap();
        for y in 16..199 {
            for x in [35, 61] {
                assert!((after.get(y * 171 + x)[0] - 0.58).abs() < 0.002);
            }
            assert_eq!(after.get(y * 171 + 139), base.get(y * 171 + 139));
        }
        assert_eq!(after.get(217 * 171 + 61), base.get(217 * 171 + 61));
        let mask = LocalLayer {
            shape: Shape::Brush,
            action: Action::Strands,
            strokes: vec![
                BrushStroke {
                    points: vec![[35., 8.], [35., 95.]],
                    radius: 6.,
                    feather: 8.,
                    erase: false,
                },
                BrushStroke {
                    points: vec![[35., 50.]],
                    radius: 7.,
                    feather: 0.,
                    erase: true,
                },
            ],
            ..Default::default()
        };
        let after = crate::local::apply(&base, &[mask], None, &mut None)
            .unwrap()
            .unwrap();
        assert_eq!(after.get(117 * 171 + 61), base.get(117 * 171 + 61));
        assert!((after.get(180 * 171 + 61)[0] - 0.58).abs() < 0.002);
    }
}
